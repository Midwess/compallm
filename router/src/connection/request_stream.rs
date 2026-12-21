use super::buffer::{Buffer, BufferPool};
use crate::IO_BUFFER_BYTES;
use bytes::{BufMut, Bytes};
use file_temp::{Pool, VirTemp};
use http::HeaderMap;
use std::{io, mem};
use tokio::{io::AsyncReadExt, net::TcpStream};

pub(super) struct RequestStream {
    socket: TcpStream,
    url: String,
    headers: HeaderMap,
    prefix: Bytes,
    prefix_read: usize,
    buffer: Buffer,
    files: Pool,
    spill: Option<VirTemp>,
    replaying: bool,
}

impl RequestStream {
    pub(super) fn new(
        socket: TcpStream,
        url: String,
        headers: HeaderMap,
        prefix: Bytes,
        buffers: &BufferPool,
        files: Pool,
    ) -> Self {
        Self {
            socket,
            url,
            headers,
            prefix,
            prefix_read: 0,
            buffer: buffers.acquire(),
            files,
            spill: None,
            replaying: false,
        }
    }

    pub(super) fn into_inner(self) -> io::Result<TcpStream> {
        if self.prefix_read != self.prefix.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "consume buffered request bytes before taking the socket",
            ));
        }
        Ok(self.socket)
    }

    pub(super) fn socket_mut(&mut self) -> &mut TcpStream {
        &mut self.socket
    }

    pub(super) async fn read_body_chunk(&mut self, limit: usize) -> io::Result<&[u8]> {
        if self.replaying {
            return Err(io::Error::other("cannot read live body during replay"));
        }
        if self.prefix_read < self.prefix.len() {
            let start = self.prefix_read;
            self.prefix_read += limit.min(self.prefix.len() - start);
            return Ok(&self.prefix[start..self.prefix_read]);
        }
        if self.buffer.bytes.len() == IO_BUFFER_BYTES && limit != 0 {
            self.flush_batch()
                .await
                .map_err(|error| io::Error::other(RetentionWriteError(error)))?;
        }
        let start = self.buffer.bytes.len();
        let count = limit.min(IO_BUFFER_BYTES - start);
        if count == 0 {
            return Ok(&[]);
        }
        self.buffer.prepare();
        self.socket
            .read_buf(&mut (&mut self.buffer.bytes).limit(count))
            .await?;
        Ok(&self.buffer.bytes[start..])
    }

    pub(super) async fn flush_retention(&mut self) -> io::Result<()> {
        if !self.replaying && self.spill.is_some() && !self.buffer.bytes.is_empty() {
            self.flush_batch().await?;
        }
        Ok(())
    }

    async fn flush_batch(&mut self) -> io::Result<()> {
        let file = match &mut self.spill {
            Some(file) => file,
            None => self.spill.insert(self.files.retrieve().await?),
        };
        let (result, bytes) = file.write_all(mem::take(&mut self.buffer.bytes)).await;
        self.buffer.bytes = bytes;
        result?;
        self.buffer.bytes.clear();
        Ok(())
    }

    pub(super) async fn read_retained(&mut self, offset: usize, limit: usize) -> io::Result<&[u8]> {
        if !self.replaying {
            self.flush_retention().await?;
            self.replaying = true;
        }
        if offset < self.prefix_read {
            let end = offset + limit.min(self.prefix_read - offset);
            return Ok(&self.prefix[offset..end]);
        }
        let offset = offset - self.prefix_read;
        let bytes = if let Some(file) = &mut self.spill {
            let (result, bytes) = file
                .read_at(mem::take(&mut self.buffer.bytes), offset as u64)
                .await;
            self.buffer.bytes = bytes;
            result?;
            self.buffer.bytes.as_slice()
        } else {
            self.buffer
                .bytes
                .get(offset..)
                .ok_or(io::ErrorKind::UnexpectedEof)?
        };
        Ok(&bytes[..bytes.len().min(limit)])
    }

    pub(super) fn url(&self) -> &str {
        &self.url
    }
    pub(super) fn headers(&self) -> &HeaderMap {
        &self.headers
    }
}

#[derive(Debug, thiserror::Error)]
#[error("request retention write failed")]
pub(crate) struct RetentionWriteError(#[source] pub(crate) io::Error);

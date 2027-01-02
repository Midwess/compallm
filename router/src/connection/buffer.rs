use super::{Connection, request_stream::RequestStream};
use crate::IO_BUFFER_BYTES;
use bytes::Bytes;
use file_temp::Pool;
use http::{HeaderMap, Method};
use std::{cell::RefCell, mem, net::SocketAddr, rc::Rc};
use tokio::net::TcpStream;

const MAX_IDLE_BUFFERS: usize = 16;

/// Reusable storage for connections accepted on one worker.
#[derive(Default)]
pub struct ConnectionStorage {
    buffers: BufferPool,
    files: Pool,
}

impl ConnectionStorage {
    /// Builds a connection from parsed metadata and bytes already read from its TCP stream.
    pub fn open(
        &self,
        socket: TcpStream,
        peer: SocketAddr,
        method: Method,
        url: String,
        headers: HeaderMap,
        prefix: Bytes,
    ) -> Connection {
        let stream = RequestStream::new(
            socket,
            url,
            headers,
            prefix,
            &self.buffers,
            self.files.clone(),
        );
        Connection::new(peer, method, stream)
    }
}

#[derive(Clone, Default)]
pub(crate) struct BufferPool(Rc<RefCell<Vec<Vec<u8>>>>);

impl BufferPool {
    pub(super) fn acquire(&self) -> Buffer {
        Buffer {
            bytes: Vec::new(),
            pool: self.clone(),
        }
    }
}

pub(super) struct Buffer {
    pub(super) bytes: Vec<u8>,
    pool: BufferPool,
}

impl Buffer {
    pub(super) fn prepare(&mut self) {
        self.take_idle();
        if self.bytes.capacity() < IO_BUFFER_BYTES {
            self.bytes.reserve_exact(IO_BUFFER_BYTES - self.bytes.len());
        }
    }

    fn take_idle(&mut self) {
        if self.bytes.capacity() == 0
            && let Some(bytes) = self.pool.0.borrow_mut().pop()
        {
            self.bytes = bytes;
        }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if self.bytes.capacity() == IO_BUFFER_BYTES {
            let mut idle = self.pool.0.borrow_mut();
            if idle.len() < MAX_IDLE_BUFFERS {
                self.bytes.clear();
                idle.push(mem::take(&mut self.bytes));
            }
        }
    }
}

const CHUNK_PREFIX: usize = IO_BUFFER_BYTES.ilog(16) as usize + 3;

pub(crate) struct ChunkBuffer(Box<[u8]>);

impl Default for ChunkBuffer {
    fn default() -> Self {
        Self(vec![0; CHUNK_PREFIX + IO_BUFFER_BYTES + 2].into_boxed_slice())
    }
}

impl ChunkBuffer {
    pub(crate) fn payload(&mut self) -> &mut [u8] {
        &mut self.0[CHUNK_PREFIX..CHUNK_PREFIX + IO_BUFFER_BYTES]
    }

    pub(crate) fn frame(&mut self, written: usize) -> &[u8] {
        let mut size = written;
        let mut start = CHUNK_PREFIX - 2;
        while size != 0 {
            start -= 1;
            self.0[start] = b"0123456789abcdef"[size & 15];
            size >>= 4;
        }
        self.0[CHUNK_PREFIX - 2] = b'\r';
        self.0[CHUNK_PREFIX - 1] = b'\n';
        self.0[CHUNK_PREFIX + written] = b'\r';
        self.0[CHUNK_PREFIX + written + 1] = b'\n';
        &self.0[start..CHUNK_PREFIX + written + 2]
    }
}

/// Where a [`ChunkWriter`] sends its chunks.
pub(crate) trait ChunkTarget {
    type Error;

    async fn write_frame(&mut self, frame: &[u8]) -> Result<(), Self::Error>;
}

/// Joins small writes into full HTTP chunks.
pub(crate) struct ChunkWriter<'a> {
    buffer: &'a mut ChunkBuffer,
    pending: usize,
}

impl<'a> ChunkWriter<'a> {
    pub(crate) fn new(buffer: &'a mut ChunkBuffer) -> Self {
        Self { buffer, pending: 0 }
    }

    pub(crate) async fn write<T: ChunkTarget>(
        &mut self,
        mut bytes: &[u8],
        target: &mut T,
    ) -> Result<(), T::Error> {
        while !bytes.is_empty() {
            let free = &mut self.buffer.payload()[self.pending..];
            let (part, rest) = bytes.split_at(bytes.len().min(free.len()));
            free[..part.len()].copy_from_slice(part);
            self.pending += part.len();
            bytes = rest;
            if self.pending == IO_BUFFER_BYTES {
                self.flush(target).await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn flush<T: ChunkTarget>(&mut self, target: &mut T) -> Result<(), T::Error> {
        match std::mem::take(&mut self.pending) {
            0 => Ok(()),
            pending => target.write_frame(self.buffer.frame(pending)).await,
        }
    }
}

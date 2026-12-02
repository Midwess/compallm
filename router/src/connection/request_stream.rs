use super::{
    buffer::{BUFFER_BYTES, Buffer, BufferPool},
    header::RequestHeader,
};
use file_temp::{Pool, VirTemp};
use futures_io::AsyncRead;
use reusable_box_future::ReusableLocalBoxFuture;
use std::{
    future::poll_fn,
    io, mem,
    pin::Pin,
    task::{Context, Poll, ready},
};

const RETENTION_LIMIT: usize = 64 * 1024 * 1024;

pub(super) struct RequestStream<R> {
    reader: R,
    retention: Retention,
    preview: RequestHeader,
    preview_offset: usize,
    delivered_bytes: bool,
    eof: bool,
}

impl<R> RequestStream<R> {
    pub(super) fn new(reader: R, files: Pool, buffers: &BufferPool, prefix: &[u8]) -> Self {
        let mut preview = buffers.acquire();
        preview.append(prefix);
        Self {
            reader,
            retention: Retention {
                state: RetentionState::Memory {
                    buffer: buffers.acquire(),
                    files: Some(files),
                },
                write: None,
            },
            preview: RequestHeader::new(preview),
            preview_offset: 0,
            delivered_bytes: false,
            eof: false,
        }
    }

    pub(super) fn into_inner(self) -> io::Result<R> {
        if self.preview_offset != self.preview.bytes().len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "consume buffered request bytes before taking the socket",
            ));
        }
        Ok(self.reader)
    }

    pub(super) fn reader(&self) -> &R {
        &self.reader
    }

    pub(super) async fn flush_retention(&mut self) -> io::Result<()> {
        poll_fn(|cx| self.retention.poll_flush(cx)).await
    }

    pub(super) fn url(&self) -> Option<&str> {
        self.preview.url()
    }

    pub(super) fn header(&self) -> Option<&RequestHeader> {
        self.preview.cached()
    }
}

impl<R: AsyncRead + Unpin> RequestStream<R> {
    pub(super) async fn read_url(&mut self) -> io::Result<&str> {
        self.preview
            .read_url(&mut self.reader, self.delivered_bytes)
            .await
    }

    pub(super) async fn read_header(&mut self) -> io::Result<&RequestHeader> {
        self.preview
            .read_header(&mut self.reader, self.delivered_bytes)
            .await
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for RequestStream<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let stream = self.get_mut();
        if buffer.is_empty() {
            return Poll::Ready(Ok(0));
        }
        ready!(stream.retention.poll_write(cx));

        let preview = &stream.preview.bytes()[stream.preview_offset..];
        let count = if !preview.is_empty() {
            let count = buffer.len().min(preview.len());
            buffer[..count].copy_from_slice(&preview[..count]);
            stream.preview_offset += count;
            count
        } else if stream.eof {
            0
        } else {
            ready!(Pin::new(&mut stream.reader).poll_read(cx, buffer))?
        };

        if count == 0 {
            stream.eof = true;
            let _ = ready!(stream.retention.poll_flush(cx));
        } else {
            stream.delivered_bytes = true;
            stream.retention.record(&buffer[..count], cx);
        }
        Poll::Ready(Ok(count))
    }
}

struct Retention {
    state: RetentionState,
    write: Option<ReusableLocalBoxFuture<io::Result<SpillFile>>>,
}

enum RetentionState {
    Memory { buffer: Buffer, files: Option<Pool> },
    Disk(SpillFile),
    Writing,
    Disabled(io::ErrorKind),
}

impl Retention {
    fn poll_write(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if matches!(self.state, RetentionState::Writing) {
            let write = self.write.as_mut().expect("scheduled spill write");
            self.state = match ready!(write.poll(cx)) {
                Ok(spill) => RetentionState::Disk(spill),
                Err(error) => RetentionState::Disabled(error.kind()),
            };
        }
        Poll::Ready(())
    }

    fn poll_flush(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_write(cx));
        if matches!(&self.state, RetentionState::Disk(spill) if !spill.buffer.bytes.is_empty())
            && let RetentionState::Disk(spill) =
                mem::replace(&mut self.state, RetentionState::Writing)
        {
            self.start_write(SpillTarget::Existing(spill.file), spill.buffer);
            ready!(self.poll_write(cx));
        }
        match self.state {
            RetentionState::Disabled(kind) => Poll::Ready(Err(kind.into())),
            _ => Poll::Ready(Ok(())),
        }
    }

    fn record(&mut self, data: &[u8], cx: &mut Context<'_>) {
        match &mut self.state {
            RetentionState::Memory { buffer, .. }
                if data.len() <= BUFFER_BYTES - buffer.bytes.len() =>
            {
                buffer.extend(data);
                return;
            }
            RetentionState::Disk(spill) => {
                let retained = spill.file.logical_len() as usize + spill.buffer.bytes.len();
                if data.len() > RETENTION_LIMIT - retained {
                    self.state = RetentionState::Disabled(io::ErrorKind::InvalidData);
                    return;
                }
                spill.buffer.extend(data);
                if spill.buffer.bytes.len() < BUFFER_BYTES {
                    return;
                }
            }
            RetentionState::Disabled(_) | RetentionState::Writing => return,
            RetentionState::Memory { .. } => {}
        }

        match mem::replace(&mut self.state, RetentionState::Writing) {
            RetentionState::Memory {
                mut buffer,
                files: Some(files),
            } if data.len() <= RETENTION_LIMIT - buffer.bytes.len() => {
                buffer.extend(data);
                self.start_write(SpillTarget::New(files), buffer);
            }
            RetentionState::Disk(spill) => {
                self.start_write(SpillTarget::Existing(spill.file), spill.buffer)
            }
            RetentionState::Memory { files: None, .. } => {
                self.state = RetentionState::Disabled(io::ErrorKind::Unsupported);
                return;
            }
            _ => {
                self.state = RetentionState::Disabled(io::ErrorKind::InvalidData);
                return;
            }
        }
        let _ = self.poll_write(cx);
    }

    fn start_write(&mut self, target: SpillTarget, buffer: Buffer) {
        let pending = write_batch(target, buffer);
        match &mut self.write {
            Some(write) => write.set(pending),
            None => self.write = Some(ReusableLocalBoxFuture::new(pending)),
        }
    }
}

struct SpillFile {
    file: VirTemp,
    buffer: Buffer,
}

enum SpillTarget {
    New(Pool),
    Existing(VirTemp),
}

async fn write_batch(target: SpillTarget, mut buffer: Buffer) -> io::Result<SpillFile> {
    let mut file = match target {
        SpillTarget::New(files) => files.retrieve().await?,
        SpillTarget::Existing(file) => file,
    };
    let (result, bytes) = file.write_all(mem::take(&mut buffer.bytes)).await;
    buffer.bytes = bytes;
    result?;
    buffer.bytes.clear();
    Ok(SpillFile { file, buffer })
}

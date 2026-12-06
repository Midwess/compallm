use super::buffer::{Buffer, BufferPool};
use std::{
    io::{self, IoSlice},
    mem,
};
use tokio_uring::{
    buf::{
        BoundedBuf,
        fixed::{FixedBuf, FixedBufPool},
    },
    net::TcpStream,
};

pub const RING_BUFFER_BYTES: usize = 8 * 1024;
const FIXED_BUFFERS: usize = 32;

/// Socket buffers owned by one ring worker.
#[derive(Clone, Default)]
pub struct RingBuffers {
    fixed: Option<FixedBufPool<Vec<u8>>>,
    reusable: BufferPool,
}

pub struct RingChunk {
    buffer: RingBuffer,
    len: usize,
}

enum RingBuffer {
    Fixed(FixedBuf),
    Reusable(Buffer),
}

impl RingBuffers {
    /// Registers the worker pool before its first socket operation.
    pub fn register() -> io::Result<Self> {
        let fixed = FixedBufPool::new((0..FIXED_BUFFERS).map(|_| vec![0; RING_BUFFER_BYTES]));
        fixed.register()?;
        Ok(Self {
            fixed: Some(fixed),
            reusable: BufferPool::default(),
        })
    }

    fn acquire(&self, len: usize) -> RingBuffer {
        if len <= RING_BUFFER_BYTES
            && let Some(buffer) = self
                .fixed
                .as_ref()
                .and_then(|pool| pool.try_next(RING_BUFFER_BYTES))
        {
            return RingBuffer::Fixed(buffer);
        }
        RingBuffer::Reusable(self.reusable.acquire())
    }

    pub async fn read(&self, socket: &TcpStream, limit: usize) -> io::Result<RingChunk> {
        if limit == 0 {
            return Ok(RingChunk {
                buffer: RingBuffer::Reusable(self.reusable.acquire()),
                len: 0,
            });
        }
        let (len, buffer) = match self.acquire(limit) {
            RingBuffer::Fixed(buffer) => {
                let (result, buffer) = socket.read_fixed(buffer.slice(..limit)).await;
                (result?, RingBuffer::Fixed(buffer.into_inner()))
            }
            RingBuffer::Reusable(mut buffer) => {
                let bytes = buffer.take_for_read(limit);
                let (result, bytes) = socket.read(bytes.slice(..limit)).await;
                buffer.bytes = bytes.into_inner();
                (result?, RingBuffer::Reusable(buffer))
            }
        };
        Ok(RingChunk { buffer, len })
    }

    pub fn stage_write_vectored(&self, slices: &[IoSlice<'_>], limit: usize) -> Option<RingChunk> {
        let mut len = 0;
        for bytes in slices {
            len += bytes.len().min(limit - len);
            if len == limit {
                break;
            }
        }
        if len == 0 {
            return None;
        }

        let mut buffer = self.acquire(len);
        if let RingBuffer::Reusable(buffer) = &mut buffer {
            buffer.reserve(len);
        }
        let mut offset = 0;
        for bytes in slices {
            let count = bytes.len().min(len - offset);
            let end = offset + count;
            let bytes = &bytes[..count];
            match &mut buffer {
                RingBuffer::Fixed(buffer) => buffer[offset..end].copy_from_slice(bytes),
                RingBuffer::Reusable(buffer) => buffer.bytes.extend_from_slice(bytes),
            }
            offset = end;
            if offset == len {
                break;
            }
        }
        Some(RingChunk { buffer, len })
    }
}

impl AsRef<[u8]> for RingChunk {
    fn as_ref(&self) -> &[u8] {
        match &self.buffer {
            RingBuffer::Fixed(buffer) => &buffer[..self.len],
            RingBuffer::Reusable(buffer) => &buffer.bytes[..self.len],
        }
    }
}

impl RingChunk {
    pub async fn write_all(self, socket: &TcpStream) -> io::Result<()> {
        if self.len == 0 {
            return Ok(());
        }
        match self.buffer {
            RingBuffer::Fixed(buffer) => socket.write_fixed_all(buffer.slice(..self.len)).await.0,
            RingBuffer::Reusable(mut buffer) => {
                let (result, bytes) = socket.write_all(mem::take(&mut buffer.bytes)).await;
                buffer.bytes = bytes;
                result
            }
        }
    }
}

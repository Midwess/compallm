use super::{Connection, RingBuffers, request_stream::RequestStream, tcp_reader::TcpReader};
use file_temp::Pool;
use http::{HeaderMap, Method};
use std::{cell::RefCell, mem, net::SocketAddr, rc::Rc};
use tokio_uring::net::TcpStream;

pub(super) const BUFFER_BYTES: usize = 128 * 1024;
const MAX_IDLE_BUFFERS: usize = 16;

/// Reusable storage for connections accepted on one worker.
#[derive(Default)]
pub struct ConnectionStorage {
    buffers: BufferPool,
    ring_buffers: RingBuffers,
    files: Pool,
}

impl ConnectionStorage {
    pub fn new(ring_buffers: RingBuffers) -> Self {
        Self {
            buffers: BufferPool::default(),
            ring_buffers,
            files: Pool::default(),
        }
    }

    /// Builds a connection from parsed metadata and bytes already read from its TCP stream.
    pub fn open(
        &self,
        socket: TcpStream,
        peer: SocketAddr,
        method: Method,
        url: String,
        headers: HeaderMap,
        prefix: &[u8],
    ) -> Connection {
        let reader = TcpReader::new(socket, self.ring_buffers.clone());
        let stream = RequestStream::new(
            reader,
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
    pub(super) fn extend(&mut self, bytes: &[u8]) {
        self.take_idle();
        if self.bytes.capacity() == 0 {
            self.bytes.reserve_exact(BUFFER_BYTES.max(bytes.len()));
        }
        self.bytes.extend_from_slice(bytes);
    }

    pub(super) fn append(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.take_idle();
            self.bytes.extend_from_slice(bytes);
        }
    }

    pub(super) fn reserve(&mut self, len: usize) {
        self.take_idle();
        self.bytes.reserve(len);
    }

    pub(super) fn take_for_read(&mut self, len: usize) -> Vec<u8> {
        self.reserve(len);
        mem::take(&mut self.bytes)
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
        if (1..=2 * BUFFER_BYTES).contains(&self.bytes.capacity()) {
            let mut idle = self.pool.0.borrow_mut();
            if idle.len() < MAX_IDLE_BUFFERS {
                self.bytes.clear();
                idle.push(mem::take(&mut self.bytes));
            }
        }
    }
}

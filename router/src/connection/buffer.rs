use super::{Connection, request_stream::RequestStream};
use bytes::Bytes;
use file_temp::Pool;
use http::{HeaderMap, Method};
use std::{cell::RefCell, mem, net::SocketAddr, rc::Rc};
use tokio::net::TcpStream;

pub(super) const BUFFER_BYTES: usize = 128 * 1024;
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
        if self.bytes.capacity() < BUFFER_BYTES {
            self.bytes.reserve_exact(BUFFER_BYTES - self.bytes.len());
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
        if (1..=2 * BUFFER_BYTES).contains(&self.bytes.capacity()) {
            let mut idle = self.pool.0.borrow_mut();
            if idle.len() < MAX_IDLE_BUFFERS {
                self.bytes.clear();
                idle.push(mem::take(&mut self.bytes));
            }
        }
    }
}

use super::request_stream::RequestStream;
use hero::cancellation::{CancellationToken, FutureExtension};
use http::{HeaderMap, Method};
use socket2::SockRef;
use std::{
    io,
    net::{Shutdown, SocketAddr},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const REJECTION_DRAIN_BYTES: u64 = 1024 * 1024;
const REJECTION_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

pub struct Connection {
    peer_addr: SocketAddr,
    method: Method,
    stream: RequestStream,
}

impl Connection {
    pub(super) fn new(peer_addr: SocketAddr, method: Method, stream: RequestStream) -> Self {
        Self {
            peer_addr,
            method,
            stream,
        }
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer_addr
    }

    pub fn method(&self) -> &Method {
        &self.method
    }

    pub fn url(&self) -> &str {
        self.stream.url()
    }

    pub fn headers(&self) -> &HeaderMap {
        self.stream.headers()
    }

    /// Writes a complete buffer. Canceling a pending write shuts down the socket.
    pub async fn write_all(&mut self, buffer: &[u8]) -> io::Result<()> {
        let socket = self.stream.socket_mut();
        let mut pending = PendingWrite(Some(socket));
        let result = pending
            .0
            .as_mut()
            .expect("pending write")
            .write_all(buffer)
            .await;
        pending.0 = None;
        result
    }

    pub(crate) async fn finish_rejection(&mut self) -> io::Result<()> {
        let socket = self.stream.socket_mut();
        socket.shutdown().await?;
        let deadline = CancellationToken::current_or_new().child_timeout(REJECTION_DRAIN_TIMEOUT);
        let mut unread = socket.take(REJECTION_DRAIN_BYTES);
        let mut discard = tokio::io::sink();
        // Closing with unread upload data can reset the socket after the HTTP error was sent.
        let _ = tokio::io::copy(&mut unread, &mut discard)
            .with_cancel(&deadline)
            .await;
        Ok(())
    }

    /// Flushes a partial spill batch after a caller-defined body boundary.
    pub async fn flush_retention(&mut self) -> io::Result<()> {
        self.stream.flush_retention().await
    }

    pub(crate) async fn read_body_chunk(&mut self, limit: usize) -> io::Result<&[u8]> {
        self.stream.read_body_chunk(limit).await
    }

    pub(crate) async fn read_retained(&mut self, offset: usize, limit: usize) -> io::Result<&[u8]> {
        self.stream.read_retained(offset, limit).await
    }

    /// Takes the native stream once the prefetched bytes have been consumed.
    pub fn into_stream(self) -> io::Result<TcpStream> {
        self.stream.into_inner()
    }
}

struct PendingWrite<'a>(Option<&'a mut TcpStream>);

impl Drop for PendingWrite<'_> {
    fn drop(&mut self) {
        if let Some(socket) = self.0.as_deref() {
            let _ = SockRef::from(socket).shutdown(Shutdown::Both);
        }
    }
}

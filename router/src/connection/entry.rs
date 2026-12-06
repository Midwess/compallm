use super::{request_stream::RequestStream, tcp_reader::TcpReader};
use futures_io::AsyncRead;
use http::{HeaderMap, Method};
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};
use tokio_uring::{BufResult, buf::BoundedBuf, net::TcpStream};

pub struct Connection {
    peer_addr: SocketAddr,
    method: Method,
    stream: RequestStream<TcpReader>,
}

impl Connection {
    pub(super) fn new(
        peer_addr: SocketAddr,
        method: Method,
        stream: RequestStream<TcpReader>,
    ) -> Self {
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

    /// Writes a complete buffer on the connection's ring and returns the buffer.
    ///
    /// Resume a pending read before writing.
    /// Canceling a pending write shuts down the socket.
    pub async fn write_all<B: BoundedBuf>(&mut self, buffer: B) -> BufResult<(), B> {
        self.stream.reader().write_all(buffer).await
    }

    /// Flushes a partial spill batch after a caller-defined body boundary.
    pub async fn flush_retention(&mut self) -> io::Result<()> {
        self.stream.flush_retention().await
    }

    /// Takes the native stream once all buffered bytes have been consumed and no read is pending.
    pub fn into_stream(self) -> io::Result<TcpStream> {
        self.stream.into_inner()?.into_inner()
    }
}

impl AsyncRead for Connection {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_read(cx, buffer)
    }
}

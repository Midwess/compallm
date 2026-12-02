use super::{
    BufferPool, RequestHeader, RingBuffers, request_stream::RequestStream, tcp_reader::TcpReader,
};
use file_temp::Pool;
use futures_io::AsyncRead;
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};
use tokio_uring::{BufResult, buf::BoundedBuf, net::TcpStream};

pub struct Connection {
    peer_addr: SocketAddr,
    stream: RequestStream<TcpReader>,
}

impl Connection {
    pub(crate) fn new(
        socket: TcpStream,
        peer_addr: SocketAddr,
        prefix: &[u8],
        files: Pool,
        buffers: &BufferPool,
        ring_buffers: RingBuffers,
    ) -> Self {
        let reader = TcpReader::new(socket, ring_buffers);
        Self {
            peer_addr,
            stream: RequestStream::new(reader, files, buffers, prefix),
        }
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer_addr
    }

    /// Returns the cached HTTP/1 request target.
    pub fn url(&self) -> Option<&str> {
        self.stream.url()
    }

    /// Returns the cached HTTP/1 request head.
    pub fn header(&self) -> Option<&RequestHeader> {
        self.stream.header()
    }

    /// Caches the request target before the first stream read.
    pub async fn read_url(&mut self) -> io::Result<&str> {
        self.stream.read_url().await
    }

    /// Caches the request head before the first stream read.
    pub async fn read_header(&mut self) -> io::Result<&RequestHeader> {
        self.stream.read_header().await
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

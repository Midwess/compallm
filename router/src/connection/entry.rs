use super::request_stream::RequestStream;
use futures_io::AsyncRead;
use http::{HeaderMap, Method};
use socket2::SockRef;
use std::{
    io,
    net::{Shutdown, SocketAddr},
    pin::Pin,
    task::{Context, Poll},
};
use tokio::{io::AsyncWriteExt, net::TcpStream};
use tokio_util::compat::Compat;

pub struct Connection {
    peer_addr: SocketAddr,
    method: Method,
    stream: RequestStream<Compat<TcpStream>>,
}

impl Connection {
    pub(super) fn new(
        peer_addr: SocketAddr,
        method: Method,
        stream: RequestStream<Compat<TcpStream>>,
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

    /// Writes a complete buffer. Canceling a pending write shuts down the socket.
    pub async fn write_all(&mut self, buffer: &[u8]) -> io::Result<()> {
        let socket = self.stream.reader_mut().get_mut();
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

    /// Flushes a partial spill batch after a caller-defined body boundary.
    pub async fn flush_retention(&mut self) -> io::Result<()> {
        self.stream.flush_retention().await
    }

    /// Takes the native stream once the prefetched bytes have been consumed.
    pub fn into_stream(self) -> io::Result<TcpStream> {
        Ok(self.stream.into_inner()?.into_inner())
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

impl AsyncRead for Connection {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_read(cx, buffer)
    }
}

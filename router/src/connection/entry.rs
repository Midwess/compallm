use super::{BufferPool, RequestHeader, request_stream::RequestStream, tcp_reader::TcpReader};
use compallm_core::model::Model;
use file_temp::Pool;
use futures_io::AsyncRead;
use midwess_uring::net::TcpStream;
use std::{
    io,
    net::SocketAddr,
    os::fd::OwnedFd,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

/// Events supplied by the router.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    Connected,
}

pub struct Connection {
    model: Arc<Model>,
    peer_addr: SocketAddr,
    stream: RequestStream<TcpReader>,
}

/// A connection and its component declarations.
pub struct ConfiguredConnection<Declarations> {
    connection: Connection,
    declarations: Declarations,
}

impl<Declarations> ConfiguredConnection<Declarations> {
    pub fn declarations(&self) -> &Declarations {
        &self.declarations
    }

    pub fn into_parts(self) -> (Connection, Declarations) {
        (self.connection, self.declarations)
    }
}

impl Connection {
    pub(crate) fn new(
        model: Arc<Model>,
        socket: OwnedFd,
        files: Option<Pool>,
        buffers: &BufferPool,
    ) -> io::Result<Self> {
        let socket = std::net::TcpStream::from(socket);
        let peer_addr = socket.peer_addr()?;
        let reader = TcpReader::new(TcpStream::from_std(socket), buffers);
        Ok(Self {
            model,
            peer_addr,
            stream: RequestStream::new(reader, files, buffers),
        })
    }

    pub fn model(&self) -> &Model {
        &self.model
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer_addr
    }

    /// Attaches component declarations for connection events.
    ///
    /// ```
    /// use router::{Connection, ConnectionEvent::Connected, sec::orchestrator};
    /// use router::sec::Mut;
    /// use std::io;
    ///
    /// use RequestEvent::{Authorized, HeadReady};
    ///
    /// #[derive(Debug, PartialEq, Eq)]
    /// enum RequestEvent {
    ///     HeadReady,
    ///     Authorized,
    /// }
    ///
    /// async fn read_head(mut connection: Mut<'_, Connection>) -> io::Result<()> {
    ///     connection.read_header().await?;
    ///     Ok(())
    /// }
    ///
    /// # async fn load_policy() -> io::Result<()> { Ok(()) }
    /// # async fn load_limits() -> io::Result<()> { Ok(()) }
    /// # async fn authorize(_: Mut<'_, Connection>) -> io::Result<()> { Ok(()) }
    /// # async fn forward(_: Mut<'_, Connection>) -> io::Result<()> { Ok(()) }
    ///
    /// fn configure(connection: Connection) {
    ///     let configured = connection.with_components(orchestrator! {
    ///         on Connected {
    ///             async read_head;
    ///         }
    ///         on HeadReady {
    ///             parallel {
    ///                 async load_policy;
    ///                 async load_limits;
    ///             }
    ///             async authorize;
    ///         }
    ///         on Authorized {
    ///             async forward;
    ///         }
    ///     });
    ///     let (_connection, _declarations) = configured.into_parts();
    /// }
    /// ```
    pub fn with_components<Declarations: sec::EventDeclarations>(
        self,
        declarations: Declarations,
    ) -> ConfiguredConnection<Declarations> {
        ConfiguredConnection {
            connection: self,
            declarations,
        }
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

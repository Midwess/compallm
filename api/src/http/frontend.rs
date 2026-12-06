use super::uring::tcp_stream::UringStream;
use http::uri::PathAndQuery;
use hyper::{
    Request, Response, StatusCode, Uri, Version,
    body::Incoming,
    client::conn::http1::{self, SendRequest},
    header::{
        CONNECTION, FORWARDED, HOST, HeaderMap, HeaderName, HeaderValue, PROXY_AUTHENTICATE,
        PROXY_AUTHORIZATION, TE, TRAILER, TRANSFER_ENCODING, UPGRADE,
    },
};
use hyper_util::rt::TokioIo;
use router::connection::RingBuffers;
use std::{
    cell::RefCell,
    io,
    net::{IpAddr, SocketAddr},
};
use tokio_uring::net::TcpStream;
use url::{Host, Url};

const MAX_CACHED_CONNECTIONS: usize = 32;

const KEEP_ALIVE: HeaderName = HeaderName::from_static("keep-alive");
const PROXY_CONNECTION: HeaderName = HeaderName::from_static("proxy-connection");
const X_FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const X_FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");
const X_FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const X_REAL_IP: HeaderName = HeaderName::from_static("x-real-ip");

#[derive(Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FrontendSettings {
    pub port: u16,
    pub host: String,
    pub public_origin: String,
}

impl Default for FrontendSettings {
    fn default() -> Self {
        Self {
            port: 4186,
            host: "127.0.0.1".into(),
            public_origin: String::new(),
        }
    }
}

#[derive(Clone)]
pub struct Frontend {
    host: Host<String>,
    port: u16,
    authority: HeaderValue,
    public_origin: Option<ForwardedOrigin>,
}

#[derive(Clone)]
struct ForwardedOrigin {
    host: HeaderValue,
    scheme: HeaderValue,
}

impl Frontend {
    pub fn new(settings: FrontendSettings) -> anyhow::Result<Self> {
        anyhow::ensure!(settings.port > 0, "Frontend port must be positive");
        let mut origin = Url::parse("http://localhost")?;
        origin.set_host(Some(&settings.host))?;
        let host = origin
            .host()
            .ok_or_else(|| anyhow::anyhow!("Frontend host is required"))?
            .to_owned();
        let public_origin = if settings.public_origin.is_empty() {
            None
        } else {
            let public = Url::parse(&settings.public_origin)?;
            let host = public
                .host_str()
                .ok_or_else(|| anyhow::anyhow!("Frontend public_origin must be an HTTP origin"))?;
            anyhow::ensure!(
                matches!(public.scheme(), "http" | "https") && public.path() == "/",
                "Frontend public_origin must be an HTTP origin"
            );
            let host = match public.port() {
                Some(port) => format!("{host}:{port}").parse()?,
                None => host.parse()?,
            };
            Some(ForwardedOrigin {
                host,
                scheme: public.scheme().parse()?,
            })
        };
        Ok(Self {
            authority: format!("{host}:{}", settings.port).parse()?,
            host,
            port: settings.port,
            public_origin,
        })
    }
}

pub(super) struct FrontendProxy {
    frontend: Frontend,
    buffers: RingBuffers,
    connections: RefCell<Vec<SendRequest<Incoming>>>,
}

impl FrontendProxy {
    pub(super) fn new(frontend: Frontend, buffers: RingBuffers) -> Self {
        Self {
            frontend,
            buffers,
            connections: RefCell::new(Vec::new()),
        }
    }

    pub(super) async fn forward(
        &self,
        mut request: Request<Incoming>,
    ) -> Result<Response<Incoming>, StatusCode> {
        let host = request.headers().get(HOST).ok_or(StatusCode::BAD_REQUEST)?;
        let (host, scheme) = match &self.frontend.public_origin {
            Some(origin) => (origin.host.clone(), origin.scheme.clone()),
            None => (host.clone(), HeaderValue::from_static("http")),
        };

        let path = request
            .uri()
            .path_and_query()
            .cloned()
            .unwrap_or_else(|| PathAndQuery::from_static("/"));
        *request.uri_mut() = Uri::from(path);
        *request.version_mut() = Version::HTTP_11;

        let headers = request.headers_mut();
        strip_hop_headers(headers);
        headers
            .entry(HOST)
            .or_insert_with(|| self.frontend.authority.clone());
        for name in [FORWARDED, X_FORWARDED_FOR, X_REAL_IP] {
            headers.remove(name);
        }
        headers.insert(X_FORWARDED_HOST, host);
        headers.insert(X_FORWARDED_PROTO, scheme);

        if let Some(mut sender) = self.take_ready() {
            match sender.try_send_request(request).await {
                Ok(response) => return Ok(self.forward_response(sender, response)),
                Err(mut error) => {
                    request = error
                        .take_message()
                        .ok_or_else(|| upstream_error(error.into_error()))?;
                }
            }
        }

        let stream = self.connect().await.map_err(upstream_error)?;
        stream.set_nodelay(true).map_err(upstream_error)?;
        let io = TokioIo::new(UringStream::new(stream, self.buffers.clone()));
        let (mut sender, connection) = http1::handshake(io).await.map_err(upstream_error)?;
        tokio_uring::spawn(async move {
            if let Err(error) = connection.await {
                tracing::debug!(%error, "Portal upstream connection closed");
            }
        });
        sender.ready().await.map_err(upstream_error)?;
        let response = sender.send_request(request).await.map_err(upstream_error)?;
        Ok(self.forward_response(sender, response))
    }

    fn forward_response(
        &self,
        sender: SendRequest<Incoming>,
        mut response: Response<Incoming>,
    ) -> Response<Incoming> {
        if !sender.is_closed() {
            let mut connections = self.connections.borrow_mut();
            if connections.len() < MAX_CACHED_CONNECTIONS {
                connections.push(sender);
            }
        }
        strip_hop_headers(response.headers_mut());
        response
    }

    fn take_ready(&self) -> Option<SendRequest<Incoming>> {
        let mut connections = self.connections.borrow_mut();
        while let Some(index) = connections
            .iter()
            .rposition(|sender| sender.is_ready() || sender.is_closed())
        {
            let sender = connections.swap_remove(index);
            if !sender.is_closed() {
                return Some(sender);
            }
        }
        None
    }

    async fn connect(&self) -> io::Result<TcpStream> {
        let port = self.frontend.port;
        let host = match &self.frontend.host {
            Host::Ipv4(addr) => {
                return TcpStream::connect(SocketAddr::new(IpAddr::V4(*addr), port)).await;
            }
            Host::Ipv6(addr) => {
                return TcpStream::connect(SocketAddr::new(IpAddr::V6(*addr), port)).await;
            }
            Host::Domain(host) => host,
        };
        let mut error = io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "no Portal upstream address",
        );
        for address in tokio::net::lookup_host((host.as_str(), port)).await? {
            match TcpStream::connect(address).await {
                Ok(stream) => return Ok(stream),
                Err(failure) => error = failure,
            }
        }
        Err(error)
    }
}

fn upstream_error(error: impl std::fmt::Display) -> StatusCode {
    tracing::warn!(%error, "Portal upstream unavailable");
    StatusCode::BAD_GATEWAY
}

fn strip_hop_headers(headers: &mut HeaderMap) {
    let connections = headers.get_all(CONNECTION);
    let mut values = connections.iter();
    if let Some(first) = values.next().cloned() {
        let additional: Vec<_> = values.cloned().collect();
        for value in std::iter::once(first).chain(additional) {
            for name in value.as_bytes().split(|byte| *byte == b',') {
                if let Ok(name) = std::str::from_utf8(name.trim_ascii()) {
                    headers.remove(name);
                }
            }
        }
    }
    for name in [
        CONNECTION,
        KEEP_ALIVE,
        PROXY_CONNECTION,
        PROXY_AUTHENTICATE,
        PROXY_AUTHORIZATION,
        TE,
        TRAILER,
        TRANSFER_ENCODING,
        UPGRADE,
    ] {
        headers.remove(name);
    }
}

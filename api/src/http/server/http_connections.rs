use crate::http::frontend::{Frontend, FrontendProxy};
use axum::{Router, body::Body, extract::ConnectInfo};
use hero::cancellation::CancellationToken;
use http_body_util::Either;
use hyper::{
    Request, Response, StatusCode, body::Incoming, header, server::conn::http1, service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    io::Cursor,
    net::SocketAddr,
    pin::{Pin, pin},
    task::{Context, Poll, ready},
};
use tokio::{
    io::{self, AsyncRead, AsyncReadExt, ReadBuf},
    net::TcpStream,
};
use tower::ServiceExt;

pub(super) struct HttpConnections {
    app: Router,
    frontend: FrontendProxy,
    http: http1::Builder,
    stop: CancellationToken,
}

impl HttpConnections {
    pub(super) fn new(app: Router, frontend: Frontend, stop: CancellationToken) -> Self {
        let mut http = http1::Builder::new();
        http.timer(TokioTimer::new());
        Self {
            app,
            frontend: FrontendProxy::new(frontend),
            http,
            stop,
        }
    }

    pub(super) async fn serve(
        &self,
        mut socket: TcpStream,
        peer: SocketAddr,
        prefix: Vec<u8>,
    ) -> hyper::Result<()> {
        let (reader, writer) = socket.split();
        let io = TokioIo::new(io::join(Prefix(Cursor::new(prefix)).chain(reader), writer));
        let service = service_fn(|mut request: Request<Incoming>| async move {
            let path = request.uri().path();
            if router::is_llm_target(path) {
                let mut response = Response::new(Either::Left(Body::empty()));
                *response.status_mut() = StatusCode::MISDIRECTED_REQUEST;
                response.headers_mut().insert(
                    header::CONNECTION,
                    header::HeaderValue::from_static("close"),
                );
                return Ok(response);
            }
            if path == "/api" || path.starts_with("/api/") {
                request.extensions_mut().insert(ConnectInfo(peer));
                return self
                    .app
                    .clone()
                    .oneshot(request.map(Body::new))
                    .await
                    .map(|response| response.map(Either::Left));
            }
            Ok(match self.frontend.forward(request).await {
                Ok(response) => response.map(Either::Right),
                Err(status) => {
                    let mut response = Response::new(Either::Left(Body::empty()));
                    *response.status_mut() = status;
                    response
                }
            })
        });
        let mut connection = pin!(self.http.serve_connection(io, service));
        tokio::select! {
            result = &mut connection => result?,
            _ = self.stop.cancelled() => {
                connection.as_mut().graceful_shutdown();
                connection.await?;
            }
        }
        Ok(())
    }
}

struct Prefix(Cursor<Vec<u8>>);

impl AsyncRead for Prefix {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        ready!(Pin::new(&mut self.0).poll_read(cx, buffer))?;
        if self.0.position() as usize == self.0.get_ref().len() {
            self.0 = Cursor::default();
        }
        Poll::Ready(Ok(()))
    }
}

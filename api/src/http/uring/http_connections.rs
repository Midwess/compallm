use super::{request_target::Prefix, tcp_stream::UringStream};
use crate::http::frontend::{Frontend, FrontendProxy};
use axum::{Router, body::Body, extract::ConnectInfo};
use hero::cancellation::CancellationToken;
use http_body_util::Either;
use hyper::{
    Request, Response, StatusCode, body::Incoming, header, server::conn::http1, service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use router::connection::RingBuffers;
use std::{net::SocketAddr, pin::pin};
use tokio_uring::net::TcpStream;
use tower::ServiceExt;

pub(super) struct HttpConnections {
    app: Router,
    frontend: FrontendProxy,
    http: http1::Builder,
    stop: CancellationToken,
}

impl HttpConnections {
    pub(super) fn new(
        app: Router,
        frontend: Frontend,
        buffers: RingBuffers,
        stop: CancellationToken,
    ) -> Self {
        let mut http = http1::Builder::new();
        http.timer(TokioTimer::new());
        Self {
            app,
            frontend: FrontendProxy::new(frontend, buffers),
            http,
            stop,
        }
    }

    pub(super) async fn serve(
        &self,
        socket: TcpStream,
        peer: SocketAddr,
        prefix: Prefix,
        buffers: RingBuffers,
    ) -> hyper::Result<()> {
        let io = TokioIo::new(UringStream::new(socket, buffers).with_prefix(prefix));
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

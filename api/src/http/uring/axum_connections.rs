use super::{request_target::Prefix, tcp_stream::UringStream};
use axum::{Router, body::Body, extract::ConnectInfo};
use hero::cancellation::CancellationToken;
use hyper::{
    Request, Response, StatusCode, body::Incoming, header, server::conn::http1, service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use router::connection::RingBuffers;
use std::{convert::Infallible, net::SocketAddr, pin::pin};
use tokio_uring::net::TcpStream;
use tower::ServiceExt;

pub(super) struct AxumConnections {
    app: Router,
    http: http1::Builder,
    stop: CancellationToken,
}

impl AxumConnections {
    pub(super) fn new(app: Router, stop: CancellationToken) -> Self {
        let mut http = http1::Builder::new();
        http.timer(TokioTimer::new());
        Self { app, http, stop }
    }

    pub(super) async fn serve(
        &self,
        socket: TcpStream,
        peer: SocketAddr,
        prefix: Prefix,
        buffers: RingBuffers,
    ) -> hyper::Result<()> {
        let io = TokioIo::new(UringStream::new(socket, prefix, buffers));
        let service = service_fn(|mut request: Request<Incoming>| async move {
            if router::is_llm_target(request.uri().path()) {
                let mut response = Response::new(Body::empty());
                *response.status_mut() = StatusCode::MISDIRECTED_REQUEST;
                response.headers_mut().insert(
                    header::CONNECTION,
                    header::HeaderValue::from_static("close"),
                );
                return Ok::<_, Infallible>(response);
            }
            request.extensions_mut().insert(ConnectInfo(peer));
            self.app.clone().oneshot(request.map(Body::new)).await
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

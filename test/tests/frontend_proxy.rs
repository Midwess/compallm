use axum::{
    Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, State},
    http::{Request, StatusCode},
    response::Response,
    routing::{get, post},
};
use compallm_api::http::{
    frontend::{Frontend, FrontendSettings},
    server,
};
use futures_util::StreamExt;
use std::{
    convert::Infallible,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Notify, oneshot},
};

#[tokio::test]
async fn portal_proxy_streams_both_directions_and_keeps_cookie_delivery() {
    let received = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    let upstream_peer = Arc::new(AtomicU16::new(0));
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = upstream_listener.local_addr().unwrap().port();
    let state = (received.clone(), finish.clone(), upstream_peer.clone());
    async fn upstream(
        State((received, finish, upstream_peer)): State<(Arc<Notify>, Arc<Notify>, Arc<AtomicU16>)>,
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
        request: Request<Body>,
    ) -> Response {
        upstream_peer.store(peer.port(), Ordering::Relaxed);
        assert_eq!(
            request.uri().path_and_query().unwrap().as_str(),
            "/apiary?mode=stream"
        );
        assert_eq!(request.headers()["x-forwarded-host"], "localhost:3000");
        assert_eq!(request.headers()["x-forwarded-proto"], "http");
        assert_eq!(request.headers()["host"], "localhost:3000");
        assert!(request.headers().get("x-remove-me").is_none());
        assert!(request.headers().get("x-remove-too").is_none());
        let mut body = request.into_body().into_data_stream();
        assert_eq!(body.next().await.unwrap().unwrap(), "first");
        received.notify_one();
        let mut remaining = Vec::new();
        while let Some(chunk) = body.next().await {
            remaining.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(remaining, b"second");
        let stream = futures_util::stream::unfold((0, finish), |(index, finish)| async move {
            match index {
                0 => Some((
                    Ok::<_, Infallible>(Bytes::from_static(b"early")),
                    (1, finish),
                )),
                1 => {
                    finish.notified().await;
                    Some((Ok(Bytes::from_static(b"late")), (2, finish)))
                }
                _ => None,
            }
        });
        let mut response = Response::new(Body::from_stream(stream));
        *response.status_mut() = StatusCode::ACCEPTED;
        response
            .headers_mut()
            .append("set-cookie", "first=1; HttpOnly; Path=/".parse().unwrap());
        response
            .headers_mut()
            .append("set-cookie", "second=2; HttpOnly; Path=/".parse().unwrap());
        response
    }
    let upstream = tokio::spawn(async move {
        axum::serve(
            upstream_listener,
            Router::new()
                .route("/apiary", post(upstream))
                .route(
                    "/portal-peer",
                    get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
                        peer.port().to_string()
                    }),
                )
                .with_state(state)
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    let frontend = Frontend::new(FrontendSettings {
        host: "localhost".into(),
        port,
        ..Default::default()
    })
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, shutdown) = oneshot::channel();
    let api = Router::new()
        .route("/api/peer", get(|| async { "api route" }))
        .fallback(|| async { (StatusCode::NOT_FOUND, "api fallback") });
    let router_upstream = router::router::handler::forward_request::Upstream::new(None).unwrap();
    let key = compallm_core::authentication::LlmToken::verification_key(
        b"test-signing-secret-at-least-32-bytes",
    )
    .unwrap();
    let proxy = tokio::spawn(server::serve(
        listener,
        api,
        frontend,
        router::RouterConfig::new(sea_orm::DatabaseConnection::default(), key, router_upstream),
        async move {
            let _ = shutdown.await;
        },
    ));
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = concat!(
        "GET /api/peer HTTP/1.1\r\nHost: localhost:3000\r\n\r\n",
        "GET /api/unknown HTTP/1.1\r\nHost: localhost:3000\r\n\r\n",
        "POST /apiary?mode=stream HTTP/1.1\r\nHost: localhost:3000\r\n",
        "Transfer-Encoding: chunked\r\nConnection: x-remove-me\r\nConnection: x-remove-too\r\n",
        "X-Remove-Me: private\r\nX-Remove-Too: private\r\nX-Forwarded-Host: attacker.invalid\r\n\r\n",
        "5\r\nfirst\r\n",
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    use hero::cancellation::{CancellationToken, FutureExtension};
    let deadline = CancellationToken::timeout(std::time::Duration::from_secs(10));
    received.notified().with_cancel(&deadline).await.unwrap();
    stream.write_all(b"6\r\nsecond\r\n0\r\n\r\n").await.unwrap();
    let mut response = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        let count = stream
            .read(&mut buffer)
            .with_cancel(&deadline)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(count, 0);
        response.extend_from_slice(&buffer[..count]);
        if response.windows(5).any(|window| window == b"early") {
            break;
        }
    }
    let headers = String::from_utf8_lossy(&response).to_lowercase();
    assert!(headers.starts_with("http/1.1 200"));
    assert!(headers.contains("api routehttp/1.1 404"));
    assert!(headers.contains("api fallbackhttp/1.1 202"));
    assert_eq!(headers.matches("set-cookie:").count(), 2);
    assert!(!headers.contains("late"));
    finish.notify_one();
    let request = concat!(
        "GET /api/peer HTTP/1.1\r\nHost: localhost:3000\r\n\r\n",
        "GET /portal-peer HTTP/1.1\r\nHost: localhost:3000\r\nConnection: close\r\n\r\n",
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream
        .read_to_end(&mut response)
        .with_cancel(&deadline)
        .await
        .unwrap()
        .unwrap();
    assert!(response.windows(4).any(|window| window == b"late"));
    assert!(response.windows(9).any(|window| window == b"api route"));
    assert!(response.ends_with(upstream_peer.load(Ordering::Relaxed).to_string().as_bytes()));
    stop.send(()).unwrap();
    proxy
        .with_cancel(&deadline)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    upstream.abort();
}

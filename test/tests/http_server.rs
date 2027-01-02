use axum::{
    Router,
    body::Bytes,
    extract::ConnectInfo,
    routing::{get, post},
};
use compallm_api::http::server;
use hero::cancellation::{CancellationToken, FutureExtension};
use sea_orm::DatabaseConnection;
use std::{io, net::SocketAddr, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{Notify, oneshot},
};

#[path = "support/llm_key.rs"]
mod llm_key;
#[path = "support/usage_client.rs"]
mod usage_client;

fn router_config(
    database: DatabaseConnection,
    directory: &Path,
) -> anyhow::Result<router::RouterConfig> {
    Ok(router::RouterConfig::new(
        database,
        llm_key::verification_key(),
        None,
        Duration::from_secs(300),
        usage_client::usage_log(usage_client::OFFLINE, directory)?,
    )?)
}

#[tokio::test]
async fn the_public_listener_serves_axum_and_hands_llm_connections_to_sec() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let directory = tempfile::tempdir()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new()
            .route(
                "/api/peer",
                get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
                    let worker = std::thread::current().id();
                    let local_worker = tokio::task::spawn_local(async {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                        std::thread::current().id()
                    })
                    .await
                    .unwrap();
                    assert_eq!(local_worker, worker);
                    peer.to_string()
                }),
            )
            .route("/api/echo", post(|body: Bytes| async { body }));
        let (stop, shutdown) = oneshot::channel();
        let server = tokio::spawn(server::serve(
            listener,
            app,
            router_config(llm_key::database_with_missing_models([Some(true)], 1), directory.path())?,
            async {
                let _ = shutdown.await;
            },
        ));

        let mut axum = TcpStream::connect(address).await?;
        let peer = axum.local_addr()?.to_string();
        axum.write_all(b"GET /api/peer HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await?;
        let (status, body) = read_response(&mut axum).await?;
        assert_eq!(status, 200);
        assert_eq!(body, peer.as_bytes());

        axum.write_all(b"GET /api/peer HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await?;
        let (status, body) = read_response(&mut axum).await?;
        assert_eq!(status, 200);
        assert_eq!(body, peer.as_bytes());

        let payload: Vec<u8> = (0..96 * 1024).map(|index| (index % 251) as u8).collect();
        let head = format!(
            "POST /api/echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            payload.len(),
        );
        axum.write_all(head.as_bytes()).await?;
        for chunk in payload.chunks(4093) {
            axum.write_all(chunk).await?;
        }
        assert_eq!(read_response(&mut axum).await?, (200, payload));

        axum.write_all(b"POST /api/chat HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
            .await?;
        assert_eq!(read_response(&mut axum).await?.0, 421);
        assert_eq!(axum.read(&mut [0; 1]).await?, 0);

        let mut ollama = TcpStream::connect(address).await?;
        ollama
            .write_all(b"POST /api/chat HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\n")
            .await?;
        assert_eq!(read_response(&mut ollama).await?.0, 401);

        let mut llm = TcpStream::connect(address).await?;
        llm.write_all(b"POST /v1beta/models/gemini:streamGenerate")
            .await?;
        let body = format!(r#"{{"contents":[{{"parts":[{{"text":"{}"}}]}}]}}"#, "x".repeat(5000));
        let rest = format!(
            "Content?alt=sse HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n",
            llm_key::token(), body.len(),
        );
        llm.write_all(&[rest.as_bytes(), &body.as_bytes()[..17]].concat()).await?;
        llm.write_all(&body.as_bytes()[17..]).await?;
        assert_eq!(read_response(&mut llm).await?.0, 404);
        match llm.read(&mut [0; 1]).await {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            result => panic!("LLM connection stayed open: {result:?}"),
        }

        let mut partial = TcpStream::connect(address).await?;
        partial
            .write_all(b"GET /v1/messages HTTP/1.1\r\nHost:")
            .await?;

        let mut llm = TcpStream::connect(address).await?;
        llm.write_all(b"GET /api/chat/unknown HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await?;
        assert_eq!(read_response(&mut llm).await?.0, 404);

        let mut malformed = TcpStream::connect(address).await?;
        malformed
            .write_all(b"GET /v1/messages HTTP/1.1\r\nBroken header\r\n\r\n")
            .await?;
        assert_eq!(malformed.read(&mut [0; 1]).await?, 0);

        partial.write_all(b" localhost\r\n\r\n").await?;
        assert_eq!(read_response(&mut partial).await?.0, 405);

        let mut idle = TcpStream::connect(address).await?;
        idle.write_all(b"GET /v1/messages HTTP/1.1\r\nHost:")
            .await?;
        stop.send(()).expect("server awaiting shutdown");
        server.await??;
        match idle.read(&mut [0; 1]).await {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            result => panic!("shut down connection stayed open: {result:?}"),
        }
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("HTTP transport deadline")
}

#[tokio::test]
async fn shutdown_waits_for_an_active_axum_response() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let directory = tempfile::tempdir()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let (started, finish) = (
            std::sync::Arc::new(Notify::new()),
            std::sync::Arc::new(Notify::new()),
        );
        let app = Router::new().route(
            "/api/wait",
            get({
                let started = started.clone();
                let finish = finish.clone();
                move || async move {
                    started.notify_one();
                    finish.notified().await;
                    "done"
                }
            }),
        );
        let (stop, shutdown) = oneshot::channel();
        let mut server = tokio::spawn(server::serve(
            listener,
            app,
            router_config(DatabaseConnection::default(), directory.path())?,
            async {
                let _ = shutdown.await;
            },
        ));
        let mut stream = TcpStream::connect(address).await?;
        stream
            .write_all(b"GET /api/wait HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await?;
        started.notified().await;
        stop.send(()).expect("server awaiting shutdown");
        let check = CancellationToken::timeout(Duration::from_millis(25));
        assert!((&mut server).with_cancel(&check).await.is_err());
        finish.notify_one();
        assert_eq!(read_response(&mut stream).await?, (200, b"done".to_vec()));
        server.await??;
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("graceful shutdown deadline")
}

async fn read_response(stream: &mut TcpStream) -> anyhow::Result<(u16, Vec<u8>)> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let byte = stream.read_u8().await?;
        head.push(byte);
        if head.len() > 8192 {
            return Err(io::Error::from(io::ErrorKind::InvalidData).into());
        }
    }
    let head = std::str::from_utf8(&head)?;
    let mut lines = head.lines();
    let status = lines
        .next()
        .expect("response status line")
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()?;
    let length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(Ok(0), |(_, value)| value.trim().parse())?;
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await?;
    Ok((status, body))
}

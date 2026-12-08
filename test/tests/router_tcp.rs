use axum::http::{HeaderMap, HeaderValue, Method, header::AUTHORIZATION};
use hero::cancellation::{CancellationToken, FutureExtension};
use router::{Router, connection::ConnectionStorage};
use sea_orm::DatabaseConnection;
use sec::tasks::uring_task::UringRuntime;
use std::{io, net::SocketAddr, time::Duration};
use tokio::{io::AsyncReadExt, net::TcpStream};
use tokio_uring::net::{TcpListener, TcpStream as AcceptedStream};

async fn connect(listener: &TcpListener) -> io::Result<(TcpStream, AcceptedStream, SocketAddr)> {
    let client = TcpStream::connect(listener.local_addr()?).await?;
    let (stream, peer) = listener.accept().await?;
    Ok((client, stream, peer))
}

#[test]
fn router_responds_with_the_supplied_request_metadata() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let (mut client, stream, peer) = connect(&listener).await?;
            let router = Router::new(DatabaseConnection::default());
            let storage = ConnectionStorage::default();
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer test-key"));

            let connection = storage.open(
                stream,
                peer,
                Method::POST,
                "/v1/responses".into(),
                headers,
                &[],
            );
            router.on_connection(connection).await?;
            let mut response = Vec::new();
            client.read_to_end(&mut response).await?;
            assert!(response.starts_with(b"HTTP/1.1 501 "));
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("connection deadline")
    })
}

#[test]
fn router_checks_credentials_for_the_detected_protocol() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let router = Router::new(DatabaseConnection::default());
            let storage = ConnectionStorage::default();
            let bearer = ("authorization", "Bearer test-key");
            let anthropic = ("x-api-key", "test-key");
            let gemini = ("x-goog-api-key", "test-key");
            let cases: &[(_, &[_], _)] = &[
                ("/v1/chat/completions", &[bearer], 501),
                ("/api/chat", &[bearer], 501),
                ("/v1/messages", &[anthropic], 501),
                ("/v1beta/models/gemini:generateContent", &[gemini], 501),
                ("/v1/responses", &[anthropic], 401),
                ("/v1/messages", &[gemini], 401),
                ("/v1/messages", &[bearer, anthropic], 401),
                ("/v1/messages", &[anthropic, anthropic], 401),
            ];
            for &(path, credentials, expected) in cases {
                let (mut client, stream, peer) = connect(&listener).await?;
                let mut headers = HeaderMap::new();
                for &(name, value) in credentials {
                    headers.append(name.parse::<axum::http::HeaderName>()?, value.parse()?);
                }
                let connection =
                    storage.open(stream, peer, Method::POST, path.into(), headers, &[]);
                router.on_connection(connection).await?;
                let mut response = Vec::new();
                client.read_to_end(&mut response).await?;
                let expected = format!("HTTP/1.1 {expected} ");
                assert!(
                    response.starts_with(expected.as_bytes()),
                    "unexpected status for {path}"
                );
            }
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("connection deadline")
    })
}

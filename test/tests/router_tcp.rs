use axum::http::{
    HeaderMap, HeaderValue, Method,
    header::{AUTHORIZATION, CONTENT_LENGTH},
};
use compallm_core::authentication::LlmToken;
use hero::cancellation::{CancellationToken, FutureExtension};
use hmac::{Hmac, KeyInit, Mac};
use router::{Router, connection::ConnectionStorage};
use sec::tasks::uring_task::UringRuntime;
use sha2::Sha256;
use std::{io, net::SocketAddr, time::Duration};
use tokio::{io::AsyncReadExt, net::TcpStream};
use tokio_uring::net::{TcpListener, TcpStream as AcceptedStream};

#[path = "support/llm_key.rs"]
mod llm_key;

#[test]
fn llm_key_decodes_identity_and_matches_the_stored_verifier() -> anyhow::Result<()> {
    let key = llm_key::verification_key();
    let token = LlmToken::decode(&llm_key::token(), &key)?;
    assert_eq!(token.organization_id(), 7000000000000000000);
    assert_eq!(token.user_id(), 7000000000000000101);
    assert_eq!(token.api_key_id(), 7000000000000090001);
    let mut mac = Hmac::<Sha256>::new_from_slice(&key)?;
    mac.update(b"1");
    let stored = mac.finalize().into_bytes();
    assert!(token.matches_digest(&stored));
    assert!(!token.matches_digest(&[0; 32]));
    Ok(())
}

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
            let database = llm_key::database([Some(true)]);
            let router = Router::new(database.clone(), llm_key::verification_key());
            let storage = ConnectionStorage::default();
            let mut headers = HeaderMap::new();
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {}", llm_key::token()))?,
            );
            let body = br#"{"model":"test","input":"hello"}"#;
            headers.insert(CONTENT_LENGTH, body.len().into());

            let connection = storage.open(
                stream,
                peer,
                Method::POST,
                "/v1/responses".into(),
                headers,
                body,
            );
            router.on_connection(connection).await?;
            let mut response = Vec::new();
            client.read_to_end(&mut response).await?;
            assert!(response.starts_with(b"HTTP/1.1 501 "));
            let queries = database.into_transaction_log();
            assert_eq!(queries.len(), 1);
            let query = &queries[0].statements()[0];
            assert!(query.sql.contains(concat!(
                r#"WHERE "api_keys"."organization_id" = $1"#,
                r#" AND "api_keys"."user_id" = $2 AND "api_keys"."id" = $3"#,
            )));
            assert_eq!(
                query.values.as_ref().unwrap().0[..3],
                [
                    7000000000000000000_i64.into(),
                    7000000000000000101_i64.into(),
                    7000000000000090001_i64.into(),
                ],
            );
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
            let router = Router::new(
                llm_key::database([
                    Some(true),
                    Some(true),
                    Some(true),
                    Some(true),
                    Some(true),
                    None,
                    Some(false),
                ]),
                llm_key::verification_key(),
            );
            let storage = ConnectionStorage::default();
            let token = llm_key::token();
            let bearer_value = format!("Bearer {token}");
            let bearer = ("authorization", bearer_value.as_str());
            let anthropic = ("x-api-key", token.as_str());
            let gemini = ("x-goog-api-key", token.as_str());
            let missing_id = llm_key::encode(r#"{"org_id":"1","user_id":"2","secret":"1"}"#);
            let cases: &[(_, &[_], _)] = &[
                ("/v1/chat/completions", &[bearer], 501),
                ("/api/chat", &[bearer], 501),
                ("/v1/messages", &[anthropic], 501),
                ("/v1beta/models/gemini:generateContent", &[gemini], 501),
                ("/api/chat", &[bearer], 400),
                ("/v1/responses", &[bearer], 401),
                ("/v1/responses", &[bearer], 401),
                ("/v1/responses", &[anthropic], 401),
                ("/v1/messages", &[gemini], 401),
                ("/v1/messages", &[bearer, anthropic], 401),
                ("/v1/messages", &[anthropic, anthropic], 401),
                ("/v1/messages", &[("x-api-key", &missing_id)], 401),
                (
                    "/v1/responses",
                    &[("authorization", "Bearer sk-compallm-v1.!invalid")],
                    401,
                ),
                ("/v1/responses", &[bearer], 503),
            ];
            for &(path, credentials, expected) in cases {
                let (mut client, stream, peer) = connect(&listener).await?;
                let mut headers = HeaderMap::new();
                for &(name, value) in credentials {
                    headers.append(name.parse::<axum::http::HeaderName>()?, value.parse()?);
                }
                let body: &[u8] = match (path, expected) {
                    (_, 400) => b"{",
                    ("/v1/messages", 501) => br#"{"model":"test","max_tokens":10,"messages":[{"role":"user","content":"hello"}]}"#,
                    ("/v1beta/models/gemini:generateContent", 501) => br#"{"contents":[{"parts":[{"text":"hello"}]}]}"#,
                    (_, 501) => br#"{"model":"test","messages":[{"role":"user","content":"hello"}]}"#,
                    _ => b"",
                };
                headers.insert(CONTENT_LENGTH, body.len().into());
                let connection =
                    storage.open(stream, peer, Method::POST, path.into(), headers, body);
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

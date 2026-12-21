use axum::http::{
    HeaderMap, HeaderValue, Method,
    header::{AUTHORIZATION, CONTENT_LENGTH},
};
use compallm_core::authentication::LlmToken;
use hero::cancellation::{CancellationToken, FutureExtension};
use hmac::{Hmac, KeyInit, Mac};
use router::{Router, connection::ConnectionStorage, router::handler::forward_request::Upstream};
use sea_orm::{DbBackend, DbErr, MockDatabase};
use sha2::Sha256;
use std::{io, net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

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

async fn connect(listener: &TcpListener) -> io::Result<(TcpStream, TcpStream, SocketAddr)> {
    let client = TcpStream::connect(listener.local_addr()?).await?;
    let (stream, peer) = listener.accept().await?;
    Ok((client, stream, peer))
}

#[tokio::test]
async fn router_delivers_early_error_with_unread_upload() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let database = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::ConnectionAcquire(sea_orm::ConnAcquireErr::Timeout)])
            .into_connection();
        let router = Router::new(router::RouterConfig::new(
            database,
            llm_key::verification_key(),
            Upstream::new(None)?,
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (mut client, stream, peer) = connect(&listener).await?;
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", llm_key::token()))?,
        );
        headers.insert(CONTENT_LENGTH, HeaderValue::from_static("228591"));
        client.write_all(&[b'x'; 8192]).await?;
        let connection = ConnectionStorage::default().open(
            stream,
            peer,
            Method::POST,
            "/v1/responses".into(),
            headers,
            axum::body::Bytes::new(),
        );
        let (_, response) = tokio::try_join!(router.on_connection(connection), async move {
            let mut response = Vec::new();
            client.read_to_end(&mut response).await?;
            client.shutdown().await?;
            Ok::<_, router::RouterError>(response)
        })?;
        assert!(response.starts_with(b"HTTP/1.1 503 "));
        assert!(response.ends_with(b"\r\n\r\n"));
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("connection deadline")
}

#[tokio::test]
async fn router_responds_with_the_supplied_request_metadata() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (mut client, stream, peer) = connect(&listener).await?;
        let database = llm_key::database_with_missing_models([Some(true)], 1);
        let router = Router::new(router::RouterConfig::new(
            database.clone(),
            llm_key::verification_key(),
            Upstream::new(None)?,
        ));
        let storage = ConnectionStorage::default();
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", llm_key::token()))?,
        );
        let body = br#"{"input":[{"role":"user","content":"hello"}],"model":"test"}"#;
        headers.insert(CONTENT_LENGTH, body.len().into());

        let connection = storage.open(
            stream,
            peer,
            Method::POST,
            "/v1/responses".into(),
            headers,
            axum::body::Bytes::from_static(body),
        );
        router.on_connection(connection).await?;
        let mut response = Vec::new();
        client.read_to_end(&mut response).await?;
        assert!(response.starts_with(b"HTTP/1.1 404 "));
        let queries = database.into_transaction_log();
        assert_eq!(queries.len(), 2);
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
}

#[tokio::test]
async fn router_checks_credentials_for_the_detected_protocol() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let router = Router::new(router::RouterConfig::new(
            llm_key::database_with_missing_models([
                Some(true),
                Some(true),
                Some(true),
                Some(true),
                Some(true),
                Some(true),
                None,
                Some(false),
            ], 4),
            llm_key::verification_key(),
            Upstream::new(None)?,
        ));
        let storage = ConnectionStorage::default();
        let token = llm_key::token();
        let bearer_value = format!("Bearer {token}");
        let bearer = ("authorization", bearer_value.as_str());
        let anthropic = ("x-api-key", token.as_str());
        let gemini = ("x-goog-api-key", token.as_str());
        let missing_id = llm_key::encode(r#"{"org_id":"1","user_id":"2","secret":"1"}"#);
        let cases: &[(_, &[_], _)] = &[
            ("/v1/chat/completions", &[bearer], 404),
            ("/api/chat", &[bearer], 404),
            ("/v1/messages", &[anthropic], 404),
            ("/v1beta/models/gemini:generateContent", &[gemini], 404),
            ("/api/chat", &[bearer], 400),
            ("/v1/chat/completions", &[bearer], 400),
            ("/v1/responses", &[bearer], 401),
            ("/v1/responses", &[bearer], 401),
            ("/v1/responses", &[anthropic], 401),
            ("/v1/messages", &[gemini], 401),
            ("/v1/messages", &[bearer, anthropic], 401),
            ("/v1/messages", &[anthropic, anthropic], 401),
            ("/v1/messages", &[("x-api-key", &missing_id)], 401),
            (
                "/v1/responses",
                &[("authorization", "Bearer sk-!invalid")],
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
                ("/v1/chat/completions", 400) => {
                    br#"{"model":"test","messages":[{"role":"user","content":"hello"}],"model":"other"}"#
                }
                (_, 400) => b"{",
                ("/v1/messages", 404) => {
                    br#"{"model":"test","max_tokens":10,"messages":[{"role":"user","content":"hello"}]}"#
                }
                ("/v1beta/models/gemini:generateContent", 404) => {
                    br#"{"contents":[{"parts":[{"text":"hello"}]}]}"#
                }
                (_, 404) => br#"{"model":"test","messages":[{"role":"user","content":"hello"}]}"#,
                _ => b"",
            };
            headers.insert(CONTENT_LENGTH, body.len().into());
            let connection = storage.open(stream, peer, Method::POST, path.into(), headers, axum::body::Bytes::from_static(body));
            router.on_connection(connection).await?;
            let mut response = Vec::new();
            client.read_to_end(&mut response).await?;
            if expected == 400 {
                let body_start = response.windows(4).position(|bytes| bytes == b"\r\n\r\n").unwrap() + 4;
                let body: serde_json::Value = serde_json::from_slice(&response[body_start..])?;
                assert!(body["error"]["message"].as_str().is_some_and(|message| !message.is_empty()));
            }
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
}

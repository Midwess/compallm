use axum::http::{
    HeaderMap, HeaderValue, Method,
    header::{AUTHORIZATION, CONTENT_LENGTH},
};
use compallm_core::authentication::LlmToken;
use hero::cancellation::{CancellationToken, FutureExtension};
use hmac::{Hmac, KeyInit, Mac};
use router::{Router, connection::ConnectionStorage};
use sea_orm::{DbBackend, DbErr, MockDatabase, MockExecResult};
use sha2::Sha256;
use std::{
    collections::BTreeMap,
    io,
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

#[path = "support/llm_key.rs"]
mod llm_key;

#[tokio::test]
async fn router_replays_on_failover_and_records_usage_for_the_selected_route() -> anyhow::Result<()>
{
    let deadline = CancellationToken::timeout(Duration::from_secs(15));
    async {
        let provider = TcpListener::bind("127.0.0.1:0").await?;
        let backup = TcpListener::bind("127.0.0.1:0").await?;
        let usage_listener = TcpListener::bind("127.0.0.1:0").await?;
        let usage_endpoint = format!("http://{}", usage_listener.local_addr()?);
        let usage_store = std::sync::Arc::new(slatedb::object_store::memory::InMemory::new());
        let usage_db = std::sync::Arc::new(slatedb::Db::open("usage", usage_store).await?);
        let usage_server = tokio::spawn(tonic::transport::Server::builder()
            .add_service(slatedb_grpc::proto::slate_db_server::SlateDbServer::new(slatedb_grpc::DbService::new(usage_db.clone())))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(usage_listener)));
        let endpoint = serde_json::json!({"mode":"fixed", "requiredInputs":[]});
        let route = |id: i64, address: SocketAddr| BTreeMap::from([
            ("route_id", id.into()),
            ("facing_model_id", 10_i64.into()),
            ("provider_model_id", (20 + id).into()),
            ("provider_id", (30 + id).into()),
            ("price_book_id", (id == 2).then_some(40_i64).into()),
            ("needs_probe", false.into()),
            ("upstream_model", "upstream".to_owned().into()),
            ("model_connections", serde_json::json!({"openai": {"path":"/v1/chat/completions", "endpoint": endpoint}}).into()),
            ("model_headers", serde_json::json!({}).into()),
            ("provider_connection", serde_json::json!({"baseUrl": format!("http://{address}"), "endpoint":endpoint, "authentication":{"type":"none"}}).into()),
            ("provider_headers", serde_json::json!({}).into()),
            ("credentials", Option::<String>::None.into()),
        ]);
        let price_rate = |id: i64, meter: &str, amount: i64| BTreeMap::from([
            ("id", id.into()),
            ("price_book_id", 40_i64.into()),
            ("meter", meter.to_owned().into()),
            ("amount", sea_orm::prelude::BigDecimal::from(amount).into()),
            ("per_quantity", sea_orm::prelude::BigDecimal::from(1_000_000_i64).into()),
            ("unit", "token".to_owned().into()),
            ("currency", "USD".to_owned().into()),
            ("estimate", false.into()),
            ("source_id", Option::<i64>::None.into()),
            ("note", Option::<String>::None.into()),
        ]);
        let database = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([[BTreeMap::from([("value", sea_orm::Value::from(
                LlmToken::decode(&llm_key::token(), &llm_key::verification_key())?.digest().to_vec(),
            ))])]])
            .append_query_results([[route(1, provider.local_addr()?)], [route(2, backup.local_addr()?)]])
            .append_query_results([[price_rate(1, "input_tokens", 2), price_rate(2, "output_tokens", 4)]])
            .append_exec_results([MockExecResult { last_insert_id: 0, rows_affected: 1 }])
            .into_connection();
        let router = Router::new(router::RouterConfig::new(
            database,
            llm_key::verification_key(),
            None,
            Duration::from_secs(300),
        )?.with_usage_store(&usage_endpoint)?);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (mut client, socket, peer) = connect(&listener).await?;
        let body = serde_json::json!({"model":"logical", "messages":[{"role":"user","content":"x".repeat(70_000)}]}).to_string();
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {}", llm_key::token()))?);
        headers.insert(CONTENT_LENGTH, body.len().into());
        let connection = ConnectionStorage::default().open(socket, peer, Method::POST,
            "/v1/chat/completions".into(), headers, axum::body::Bytes::new());

        let mock = async {
            let mut previous_attempt: Option<(Instant, Vec<u8>)> = None;
            for (listener, status) in [(&provider, 429), (&provider, 503), (&provider, 503), (&backup, 200)] {
                let (socket, _) = listener.accept().await?;
                let accepted = Instant::now();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                loop {
                    anyhow::ensure!(socket.read_line(&mut line).await? != 0, "incomplete request headers");
                    if line == "\r\n" { break; }
                    line.clear();
                }
                let mut received = Vec::new();
                loop {
                    line.clear();
                    socket.read_line(&mut line).await?;
                    let count = usize::from_str_radix(line.trim(), 16)?;
                    if count == 0 { break; }
                    let offset = received.len();
                    received.resize(offset + count, 0);
                    socket.read_exact(&mut received[offset..]).await?;
                    socket.read_exact(&mut [0; 2]).await?;
                }
                socket.read_exact(&mut [0; 2]).await?;
                if let Some((time, previous_body)) = &previous_attempt {
                    if status != 200 {
                        assert!(accepted.duration_since(*time) >= Duration::from_secs(2));
                    }
                    assert_eq!(&received, previous_body);
                }
                let body = if status == 200 {
                    r#"{"id":"result","object":"chat.completion","created":1,"model":"upstream","choices":[{"index":0,"message":{"role":"assistant","content":"fallback succeeded"},"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":3,"total_tokens":12}}"#
                } else { "" };
                socket.get_mut().write_all(format!("HTTP/1.1 {status} Provider\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await?;
                previous_attempt = Some((accepted, received));
            }
            Ok::<_, anyhow::Error>(())
        };
        let exchange = async {
            client.write_all(body.as_bytes()).await?;
            let mut response = Vec::new();
            client.read_to_end(&mut response).await?;
            assert!(response.starts_with(b"HTTP/1.1 200 "));
            assert!(String::from_utf8(response)?.contains("fallback succeeded"));
            Ok::<_, anyhow::Error>(())
        };
        tokio::try_join!(async { router.on_connection(connection).await.map_err(anyhow::Error::from) }, mock, exchange)?;
        let mut usage = usage_db.scan(..).await?;
        let facing = usage.next().await?.expect("facing usage");
        let provider = usage.next().await?.expect("provider usage");
        assert!(usage.next().await?.is_none());
        let token = LlmToken::decode(&llm_key::token(), &llm_key::verification_key())?;
        for (entry, kind, model) in [(&facing, b'f', 10_i64), (&provider, b'p', 22_i64)] {
            assert_eq!(&entry.key[..2], &[1, kind]);
            assert_eq!(&entry.key[2..10], &token.organization_id().to_be_bytes());
            assert_eq!(&entry.key[10..18], &token.user_id().to_be_bytes());
            assert_eq!(&entry.key[18..26], &model.to_be_bytes());
        }
        let facing: serde_json::Value = serde_json::from_slice(&facing.value)?;
        let provider: serde_json::Value = serde_json::from_slice(&provider.value)?;
        assert_eq!(facing["request_id"], provider["request_id"]);
        assert_eq!(facing["amount_usd"], "0.00003");
        assert_eq!(provider["route_id"], 2);
        assert_eq!(provider["usage"]["total_tokens"], 12);
        usage_server.abort();
        let _ = usage_server.await;
        usage_db.close().await?;
        Ok(())
    }.with_cancel(&deadline).await.expect("provider retry deadline")
}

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
            None,
            Duration::from_secs(300),
        )?);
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
            None,
            Duration::from_secs(300),
        )?);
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
        assert_eq!(queries.len(), 3);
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
            None,
            Duration::from_secs(300),
        )?);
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

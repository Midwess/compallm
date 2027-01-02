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
#[path = "support/usage_client.rs"]
mod usage_client;
#[path = "support/usage_server.rs"]
mod usage_server;

use usage_client::{OFFLINE, usage_log};
use usage_server::serve_usage;

#[tokio::test]
async fn router_replays_on_failover_and_records_usage_for_the_selected_route() -> anyhow::Result<()>
{
    compallm_postgres::init_id_generator("router-usage")?;
    let deadline = CancellationToken::timeout(Duration::from_secs(15));
    async {
        let provider = TcpListener::bind("127.0.0.1:0").await?;
        let backup = TcpListener::bind("127.0.0.1:0").await?;
        let directory = tempfile::tempdir()?;
        let (usage_db, usage_endpoint, usage_server) = serve_usage().await?;
        let usage = usage_log(&usage_endpoint, directory.path())?;
        let token = LlmToken::decode(&llm_key::token(), &llm_key::verification_key())?;
        let database = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([[llm_key::verifier_row(&token, *token.digest())]])
            .append_query_results([
                vec![route(1, provider.local_addr()?, None)],
                vec![
                    route(2, backup.local_addr()?, None),
                    rate(40, "input_tokens", 2),
                    rate(40, "output_tokens", 4),
                    rate(50, "input_tokens", 1),
                    rate(50, "output_tokens", 3),
                ],
            ])
            .append_exec_results([MockExecResult { last_insert_id: 0, rows_affected: 1 }])
            .into_connection();
        let router = Router::new(router::RouterConfig::new(
            database,
            llm_key::verification_key(),
            None,
            Duration::from_secs(300),
            usage.clone(),
        )?);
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
        usage.close().await;
        let mut usage = usage_db.scan(..).await?;
        let facing = usage.next().await?.expect("facing usage");
        for error in ["HTTP 429", "HTTP 503", "HTTP 503"] {
            let failed = usage.next().await?.expect("failed attempt");
            let failed = <router::usage::ProviderTokenUsage as prost::Message>::decode(failed.value)?;
            assert_eq!(failed.status(), router::usage::ProviderUsageStatus::RequestError);
            assert!(failed.error().ends_with(error));
            assert_eq!(failed.total_tokens, None);
        }
        let provider = usage.next().await?.expect("provider usage");
        assert!(usage.next().await?.is_none());
        let (facing_key, provider_key) = (facing.key, provider.key);
        let facing = <router::usage::FacingModelUsage as prost::Message>::decode(facing.value)?;
        let provider = <router::usage::ProviderTokenUsage as prost::Message>::decode(provider.value)?;
        for (key, kind, recorded_at_ms, model, id) in [
            (facing_key, b'f', facing.recorded_at_ms, 10_i64, facing.id),
            (provider_key, b't', provider.recorded_at_ms, 22_i64, provider.id),
        ] {
            let mut expected = vec![1, kind];
            expected.extend(token.organization_id().to_be_bytes());
            expected.extend(recorded_at_ms.to_be_bytes());
            expected.extend(token.user_id().to_be_bytes());
            expected.extend(model.to_be_bytes());
            expected.extend(id.to_be_bytes());
            assert_eq!(&key[..], expected);
        }
        assert_eq!(facing.id, provider.facing_model_usage_id);
        assert_eq!(facing.facing_model_revision_id, Some(11));
        assert_eq!(facing.status(), router::usage::ProviderUsageStatus::Succeeded);
        assert_eq!((facing.input_tokens, facing.output_tokens), (Some(9), Some(3)));
        let price = facing.price.expect("facing price");
        let rates: Vec<_> = price.rates.iter().map(|rate| {
            let metered = rate.metered.as_ref().expect("known rate");
            (rate.meter.as_str(), metered.amount.as_str(), metered.per_quantity.as_str())
        }).collect();
        assert_eq!(rates, [("input_tokens", "2", "1000000"), ("output_tokens", "4", "1000000")]);
        assert_eq!(provider.status(), router::usage::ProviderUsageStatus::Succeeded);
        assert_eq!(provider.router_route_id, 2);
        assert_eq!(provider.total_tokens, Some(12));
        assert_eq!(provider.input_usd_per_million_tokens.as_deref(), Some("1"));
        assert_eq!(provider.output_usd_per_million_tokens.as_deref(), Some("3"));
        usage_server.abort();
        let _ = usage_server.await;
        usage_db.close().await?;
        Ok(())
    }.with_cancel(&deadline).await.expect("provider retry deadline")
}

#[tokio::test]
async fn router_records_a_provider_timeout_as_a_request_error() -> anyhow::Result<()> {
    compallm_postgres::init_id_generator("router-usage")?;
    let deadline = CancellationToken::timeout(Duration::from_secs(10));
    async {
        let provider = TcpListener::bind("127.0.0.1:0").await?;
        let directory = tempfile::tempdir()?;
        let (usage_db, usage_endpoint, usage_server) = serve_usage().await?;
        let usage = usage_log(&usage_endpoint, directory.path())?;
        let token = LlmToken::decode(&llm_key::token(), &llm_key::verification_key())?;
        let database = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([[llm_key::verifier_row(&token, *token.digest())]])
            .append_query_results([[route(1, provider.local_addr()?, Some(300))]])
            .into_connection();
        let router = Router::new(router::RouterConfig::new(
            database,
            llm_key::verification_key(),
            None,
            Duration::from_secs(300),
            usage.clone(),
        )?);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (mut client, socket, peer) = connect(&listener).await?;
        let body = br#"{"model":"logical","messages":[{"role":"user","content":"hello"}]}"#;
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", llm_key::token()))?,
        );
        headers.insert(CONTENT_LENGTH, body.len().into());
        let connection = ConnectionStorage::default().open(
            socket,
            peer,
            Method::POST,
            "/v1/chat/completions".into(),
            headers,
            axum::body::Bytes::from_static(body),
        );
        router.on_connection(connection).await?;
        let mut response = Vec::new();
        client.read_to_end(&mut response).await?;
        assert!(response.starts_with(b"HTTP/1.1 504 "));

        usage.close().await;
        let mut usage = usage_db.scan(..).await?;
        let facing = usage.next().await?.expect("facing usage");
        let attempt = usage.next().await?.expect("provider usage");
        assert!(usage.next().await?.is_none());
        let facing = <router::usage::FacingModelUsage as prost::Message>::decode(facing.value)?;
        let attempt = <router::usage::ProviderTokenUsage as prost::Message>::decode(attempt.value)?;
        let request_error = router::usage::ProviderUsageStatus::RequestError;
        assert_eq!(
            (facing.status(), attempt.status()),
            (request_error, request_error)
        );
        assert_eq!(attempt.facing_model_usage_id, facing.id);
        assert!(attempt.error.is_some());
        assert_eq!(facing.total_tokens, None);
        usage_server.abort();
        let _ = usage_server.await;
        usage_db.close().await?;
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("provider timeout deadline")
}

#[tokio::test]
async fn router_returns_matching_protocol_responses_unchanged() -> anyhow::Result<()> {
    compallm_postgres::init_id_generator("router-usage")?;
    let deadline = CancellationToken::timeout(Duration::from_secs(10));
    async {
        let text = "x".repeat(90_000);
        let usage = r#""usage":{"prompt_tokens":9,"completion_tokens":3,"total_tokens":12}"#;
        // Each body is larger than the output buffer, so events and documents cross its end.
        let stream = format!(
            concat!(
                ": keep-alive\n\n",
                "data: {{\"id\":\"r\",\"object\":\"chat.completion.chunk\",\"provider_field\":1,",
                "\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{}\"}},\"finish_reason\":\"stop\"}}]}}\n\n",
                "data: {{\"id\":\"r\",\"object\":\"chat.completion.chunk\",\"choices\":[],{}}}\n\n",
                "data: [DONE]\n\n",
            ),
            text, usage,
        );
        let document = format!(
            concat!(
                "{{\"id\":\"r\",\"object\":\"chat.completion\",\"provider_field\":1,\"choices\":[{{\"index\":0,",
                "\"message\":{{\"role\":\"assistant\",\"content\":\"{}\"}},\"finish_reason\":\"stop\"}}],{}}}",
            ),
            text, usage,
        );
        for (options, content_type, sent) in [
            (r#","stream":true,"stream_options":{"include_usage":true}"#, "text/event-stream", stream),
            ("", "application/json", document),
        ] {
            let provider = TcpListener::bind("127.0.0.1:0").await?;
            let directory = tempfile::tempdir()?;
            let (usage_db, usage_endpoint, usage_server) = serve_usage().await?;
            let usage = usage_log(&usage_endpoint, directory.path())?;
            let token = LlmToken::decode(&llm_key::token(), &llm_key::verification_key())?;
            let database = MockDatabase::new(DbBackend::Postgres)
                .append_query_results([[llm_key::verifier_row(&token, *token.digest())]])
                .append_query_results([[route(1, provider.local_addr()?, None)]])
                .into_connection();
            let router = Router::new(router::RouterConfig::new(
                database,
                llm_key::verification_key(),
                None,
                Duration::from_secs(300),
                usage.clone(),
            )?);
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let (mut client, socket, peer) = connect(&listener).await?;
            let body = format!(
                r#"{{"model":"logical","messages":[{{"role":"user","content":"hello"}}]{options}}}"#
            );
            let mut headers = HeaderMap::new();
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {}", llm_key::token()))?,
            );
            headers.insert(CONTENT_LENGTH, body.len().into());
            let connection = ConnectionStorage::default().open(
                socket,
                peer,
                Method::POST,
                "/v1/chat/completions".into(),
                headers,
                body.into(),
            );
            let mock = async {
                let (mut socket, _) = provider.accept().await?;
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n0\r\n\r\n") {
                    anyhow::ensure!(socket.read_buf(&mut request).await? != 0, "incomplete request");
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
                    sent.len(),
                );
                socket.write_all(head.as_bytes()).await?;
                socket.write_all(sent.as_bytes()).await?;
                Ok::<_, anyhow::Error>(())
            };
            let receive = async {
                let mut response = Vec::new();
                client.read_to_end(&mut response).await?;
                Ok::<_, anyhow::Error>(response)
            };
            let (_, _, response) = tokio::try_join!(
                async {
                    let result = router.on_connection(connection).await;
                    result.map_err(anyhow::Error::from)
                },
                mock,
                receive,
            )?;
            let end = response.windows(4).position(|bytes| bytes == b"\r\n\r\n");
            let mut chunks = &response[end.expect("response headers") + 4..];
            let mut received = Vec::new();
            loop {
                let line = chunks.iter().position(|byte| *byte == b'\r').expect("chunk size");
                let size = usize::from_str_radix(std::str::from_utf8(&chunks[..line])?, 16)?;
                if size == 0 {
                    break;
                }
                received.extend_from_slice(&chunks[line + 2..][..size]);
                chunks = &chunks[line + 2 + size + 2..];
            }
            assert!(received == sent.as_bytes(), "the response body changed");

            usage.close().await;
            let row = usage_db.scan(..).await?.next().await?.expect("usage");
            let row = <router::usage::FacingModelUsage as prost::Message>::decode(row.value)?;
            assert_eq!(row.total_tokens, Some(12));
            usage_server.abort();
            let _ = usage_server.await;
            usage_db.close().await?;
        }
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("native response deadline")
}

fn route(
    id: i64,
    address: SocketAddr,
    timeout_ms: Option<u32>,
) -> BTreeMap<&'static str, sea_orm::Value> {
    let endpoint = serde_json::json!({"mode":"fixed", "requiredInputs":[]});
    let mut provider = serde_json::json!({
        "baseUrl": format!("http://{address}"),
        "endpoint": endpoint,
        "authentication": {"type":"none"},
    });
    if let Some(timeout_ms) = timeout_ms {
        provider["timeoutMs"] = timeout_ms.into();
    }
    BTreeMap::from([
        ("book_id", None::<i64>.into()),
        ("organization_id", 7000000000000000000_i64.into()),
        ("model_name", "logical".to_owned().into()),
        ("route_id", id.into()),
        ("facing_model_revision_id", 11_i64.into()),
        ("facing_model_id", 10_i64.into()),
        ("provider_model_id", (20 + id).into()),
        ("provider_id", (30 + id).into()),
        ("price_book_id", (id == 2).then_some(40_i64).into()),
        ("provider_price_book_id", (id == 2).then_some(50_i64).into()),
        ("needs_probe", false.into()),
        ("upstream_model", "upstream".to_owned().into()),
        (
            "model_connections",
            serde_json::json!({"openai": {"path":"/v1/chat/completions", "endpoint": endpoint}})
                .into(),
        ),
        ("model_headers", serde_json::json!({}).into()),
        ("provider_connection", provider.into()),
        ("provider_headers", serde_json::json!({}).into()),
        ("credentials", Option::<String>::None.into()),
    ])
}

fn rate(book_id: i64, meter: &str, amount: i64) -> BTreeMap<&'static str, sea_orm::Value> {
    use sea_orm::prelude::BigDecimal;
    BTreeMap::from([
        ("route_id", None::<i64>.into()),
        ("book_organization_id", 7000000000000000000_i64.into()),
        ("book_id", book_id.into()),
        ("when_cel", None::<String>.into()),
        ("meter", meter.to_owned().into()),
        ("amount", BigDecimal::from(amount).into()),
        ("per_quantity", BigDecimal::from(1_000_000_i64).into()),
        ("unit", "token".to_owned().into()),
        ("currency", "USD".to_owned().into()),
        ("estimate", false.into()),
    ])
}

#[tokio::test]
async fn concurrent_requests_share_reads_and_keep_their_own_results() -> anyhow::Result<()> {
    compallm_postgres::init_id_generator("router-usage")?;
    let deadline = CancellationToken::timeout(Duration::from_secs(10));
    async {
        let key = llm_key::verification_key();
        let token = |user: u64, secret: &str| {
            llm_key::encode(&format!(
                r#"{{"org_id":"7000000000000000000","user_id":"{user}","api_key_id":"{user}","secret":"{secret}"}}"#
            ))
        };
        let (first, second) = (TcpListener::bind("127.0.0.1:0").await?, TcpListener::bind("127.0.0.1:0").await?);
        let row = |user, secret: &str| {
            let token = LlmToken::decode(&token(user, secret), &key)?;
            anyhow::Ok(llm_key::verifier_row(&token, *token.digest()))
        };
        let named = |id, listener: &TcpListener, name: &str| {
            let mut route = route(id, listener.local_addr()?, None);
            route.insert("model_name", name.to_owned().into());
            anyhow::Ok(route)
        };
        // The rows come back in another order than the requests.
        let database = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row(3, "c")?, row(2, "b")?, row(1, "a")?]])
            .append_query_results([vec![named(2, &second, "second")?, named(1, &first, "first")?]])
            .into_connection();
        let directory = tempfile::tempdir()?;
        let router = Router::new(router::RouterConfig::new(
            database.clone(),
            key,
            None,
            Duration::from_secs(300),
            usage_log(OFFLINE, directory.path())?,
        )?);
        let request = async |token: String, model: &str| {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let (mut client, socket, peer) = connect(&listener).await?;
            let body = format!(r#"{{"model":"{model}","messages":[{{"role":"user","content":"hello"}}]}}"#);
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {token}"))?);
            headers.insert(CONTENT_LENGTH, body.len().into());
            let storage = ConnectionStorage::default();
            let connection = storage.open(socket, peer, Method::POST, "/v1/chat/completions".into(), headers, body.into());
            router.on_connection(connection).await?;
            let mut response = String::new();
            client.read_to_string(&mut response).await?;
            anyhow::Ok(response)
        };
        let provider = async |listener: &TcpListener, name: &str| {
            for _ in 0..if name == "first" { 2 } else { 1 } {
                let (mut socket, _) = listener.accept().await?;
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n0\r\n\r\n") {
                    anyhow::ensure!(socket.read_buf(&mut request).await? != 0, "incomplete request");
                }
                let body = format!(r#"{{"id":"r","object":"chat.completion","created":1,"model":"m","choices":[{{"index":0,"message":{{"role":"assistant","content":"from {name}"}},"finish_reason":"stop"}}]}}"#);
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await?;
            }
            anyhow::Ok(())
        };
        let (a, b, again, wrong_secret, unknown, ..) = tokio::try_join!(
            request(token(1, "a"), "first"),
            request(token(2, "b"), "second"),
            request(token(1, "a"), "first"),
            request(token(3, "wrong"), "first"),
            request(token(4, "d"), "first"),
            provider(&first, "first"),
            provider(&second, "second"),
        )?;
        for (response, expected) in [(a, "from first"), (b, "from second"), (again, "from first")] {
            assert!(response.contains(expected), "{response}");
        }
        for response in [wrong_secret, unknown] {
            assert!(response.starts_with("HTTP/1.1 401 "), "{response}");
        }
        drop(router);
        assert_eq!(database.into_transaction_log().len(), 2);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("shared reads deadline")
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
        let directory = tempfile::tempdir()?;
        let database = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::ConnectionAcquire(sea_orm::ConnAcquireErr::Timeout)])
            .into_connection();
        let router = Router::new(router::RouterConfig::new(
            database,
            llm_key::verification_key(),
            None,
            Duration::from_secs(300),
            usage_log(OFFLINE, directory.path())?,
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
        let directory = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let (mut client, stream, peer) = connect(&listener).await?;
        let database = llm_key::database_with_missing_models([Some(true)], 1);
        let router = Router::new(router::RouterConfig::new(
            database.clone(),
            llm_key::verification_key(),
            None,
            Duration::from_secs(300),
            usage_log(OFFLINE, directory.path())?,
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
        assert_eq!(
            query.values.as_ref().unwrap().0[..3],
            [
                vec![7000000000000000000_i64].into(),
                vec![7000000000000000101_i64].into(),
                vec![7000000000000090001_i64].into(),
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
        let directory = tempfile::tempdir()?;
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
            usage_log(OFFLINE, directory.path())?,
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

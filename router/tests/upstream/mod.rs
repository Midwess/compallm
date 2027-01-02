use super::super::decode_response::read_body_chunk;
use super::{Response, validate_headers};
use embedded_io_adapters::tokio_1::FromTokio;
use reqwless::request::Method;
use std::io;
use tokio::io::{AsyncWriteExt, duplex};

#[tokio::test]
async fn response_reader_checks_body_boundaries() -> io::Result<()> {
    for (wire, valid) in [
        (
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nOK\r\n0\r\n\r\n"[..],
            true,
        ),
        (&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK"[..], true),
        (
            &b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nOK"[..],
            false,
        ),
    ] {
        let (socket, mut server) = duplex(128);
        server.write_all(wire).await?;
        server.shutdown().await?;
        let mut headers = [0; 128];
        let mut socket = FromTokio::new(socket);
        let response = Response::read(&mut socket, Method::POST, &mut headers)
            .await
            .map_err(io::Error::other)?;
        assert!(validate_headers(&response).is_ok());
        let mut body = response.body().reader();
        let mut buffer = [0; 16];
        assert!(matches!(
            read_body_chunk(&mut body, &mut buffer).await,
            Ok(2)
        ));
        assert_eq!(&buffer[..2], b"OK");
        assert_eq!(
            matches!(read_body_chunk(&mut body, &mut buffer).await, Ok(0)),
            valid
        );
    }
    Ok(())
}

#[tokio::test]
async fn cross_protocol_responses_follow_the_request_stream_flag()
-> Result<(), Box<dyn std::error::Error>> {
    use super::super::{
        decode_request::{RequestDecode, decode_request},
        forward_request::{Socket, UpstreamResponse},
        handle_usage::{AttemptUsage, ReceivedUsage, handle_usage},
        protocol::RequestProtocol,
        select_provider::{ProviderTarget, SelectedProvider},
        select_response_codec::{ResponseCodecs, select_response_codec},
    };
    use super::{ResponseBuffers, forward_response};
    use crate::connection::ConnectionStorage;
    use crate::{connection::ChunkBuffer, router::ConnectionEvent::*};
    use bytes::Bytes;
    use compallm_core::catalog::configuration::{
        Connection, EndpointMode, EndpointRequirements, Protocol,
    };
    use hero::cancellation::CancellationToken;
    use http::HeaderMap;
    use sec::{Components, Orchestrator, World};
    use serde_json::{Value, json};
    use tokio::net::{TcpListener, TcpStream};

    let schedule = Orchestrator::with_error(sec::orchestrator! {
        on DecodeRequest { async decode_request; }
        on SelectResponseCodec { async select_response_codec; }
        on ForwardResponse { async forward_response; }
        on UsageReceived { async handle_usage; }
    })?;
    let mut world = World::default();
    world.insert_resource(sea_orm::DatabaseConnection::default());
    let storage = ConnectionStorage::default();
    let messages = r#"{"id":"weather","type":"message","role":"assistant","model":"demo","content":[{"type":"text","text":"Sunny in Boston."}],"stop_reason":"end_turn","usage":{"input_tokens":9,"output_tokens":3}}"#;
    let chat = r#"{"id":"weather","object":"chat.completion","created":1,"model":"demo","choices":[{"index":0,"message":{"role":"assistant","content":"Sunny in Boston."},"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":3,"total_tokens":12}}"#;
    let chat_stream = concat!(
        r#"data: {"id":"weather","object":"chat.completion.chunk","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","content":"Sunny in Boston."},"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":1,"total_tokens":10}}"#,
        "\n\n",
        r#"data: {"id":"weather","object":"chat.completion.chunk","created":1,"model":"demo","choices":[],"usage":{"prompt_tokens":9,"completion_tokens":3,"total_tokens":12}}"#,
        "\n\ndata: [DONE]\n\n",
    );
    let chat_without_usage = r#"{"id":"weather","object":"chat.completion","created":1,"model":"demo","choices":[{"index":0,"message":{"role":"assistant","content":"Sunny in Boston."},"finish_reason":"stop"}]}"#;
    for (client_protocol, provider_protocol, stream, upstream_body, expected_usage) in [
        (
            RequestProtocol::ChatCompletions,
            Protocol::Anthropic,
            false,
            messages,
            Some((9, 3, 12)),
        ),
        (
            RequestProtocol::Messages,
            Protocol::Openai,
            false,
            chat,
            Some((9, 3, 12)),
        ),
        (
            RequestProtocol::Messages,
            Protocol::Openai,
            true,
            chat_stream,
            Some((9, 3, 12)),
        ),
        (
            RequestProtocol::ChatCompletions,
            Protocol::Openai,
            true,
            chat_stream,
            Some((9, 3, 12)),
        ),
        (
            RequestProtocol::Messages,
            Protocol::Openai,
            false,
            chat_without_usage,
            None,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let client = TcpStream::connect(listener.local_addr()?).await?;
        let (socket, peer) = listener.accept().await?;
        let chat_client = matches!(client_protocol, RequestProtocol::ChatCompletions);
        let path = if chat_client {
            "/v1/chat/completions"
        } else {
            "/v1/messages"
        };
        let body = json!({"model":"demo","messages":[{"role":"user","content":"Weather in Boston?"}],"max_tokens":64,"stream":stream}).to_string();
        let mut headers = HeaderMap::new();
        headers.insert("content-length", body.len().into());
        let connection = storage.open(
            socket,
            peer,
            http::Method::POST,
            path.into(),
            headers,
            Bytes::from(body),
        );
        let (upstream, mut provider) = duplex(4096);
        let content_type = if stream {
            "text/event-stream"
        } else {
            "application/json"
        };
        provider.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{upstream_body}", upstream_body.len()).as_bytes()).await?;
        provider.shutdown().await?;
        let unused_connection = Connection {
            base_url: None,
            path: None,
            timeout_ms: None,
            query: Default::default(),
            authentication: None,
            endpoint: EndpointRequirements {
                mode: EndpointMode::Fixed,
                url_template: None,
                required_inputs: Vec::new(),
            },
        };
        let selected = Ok::<_, crate::RouterError>(SelectedProvider {
            usage: super::super::select_provider::UsageRoute {
                facing_model_revision_id: 2,
                facing_model_id: 2,
                provider_model_id: 3,
                provider_id: 4,
                price_book_id: None,
                prices: Default::default(),
            },
            route_id: 1,
            probe: None,
            target: std::sync::Arc::new(ProviderTarget {
                model: "demo".into(),
                protocol: provider_protocol,
                connection: unused_connection.clone(),
                provider_connection: unused_connection,
                model_headers: Default::default(),
                provider_headers: Default::default(),
                credential: None,
            }),
        });
        let mut components = Components::default();
        components.insert_bundle((
            connection,
            Some(client_protocol),
            RequestDecode::default(),
            Some(UpstreamResponse {
                gemini_stream: false,
                socket: FromTokio::new(Box::new(upstream) as Box<dyn Socket>),
                deadline: CancellationToken::current_or_new().child_token(),
            }),
            selected,
            None::<ResponseCodecs>,
            ResponseBuffers::default(),
        ));
        components.insert(ChunkBuffer::default());
        components.insert_bundle((ReceivedUsage::default(), AttemptUsage::default()));
        schedule
            .dispatch(&DecodeRequest, &mut components, &world)
            .await?;
        schedule
            .dispatch(&SelectResponseCodec, &mut components, &world)
            .await?;
        schedule
            .dispatch(&ForwardResponse, &mut components, &world)
            .await?;
        {
            let attempt = components.read::<AttemptUsage>()?;
            assert_eq!(
                attempt.0.as_ref().map(|report| (
                    report.prompt_tokens,
                    report.completion_tokens,
                    report.total_tokens
                )),
                expected_usage,
            );
        }
        drop(components);

        let mut client = FromTokio::new(client);
        let mut headers = [0; 1024];
        let response = Response::read(&mut client, Method::POST, &mut headers)
            .await
            .map_err(io::Error::other)?;
        assert_eq!(response.status.0, 200);
        assert!(
            response
                .headers()
                .any(|(name, value)| name.eq_ignore_ascii_case("content-type")
                    && value.starts_with(content_type.as_bytes()))
        );
        let mut body = response.body().reader();
        let mut buffer = [0; 1024];
        let mut output = Vec::new();
        loop {
            let count = read_body_chunk(&mut body, &mut buffer)
                .await
                .map_err(|_| io::Error::other("incomplete client response"))?;
            if count == 0 {
                break;
            }
            output.extend_from_slice(&buffer[..count]);
        }
        if stream {
            let output = std::str::from_utf8(&output)?;
            if chat_client {
                assert!(output.contains("data: [DONE]"));
                assert!(!output.contains("\"usage\""));
            } else {
                assert!(output.contains("event: message_stop"));
            }
        } else {
            let response: Value = serde_json::from_slice(&output)?;
            if provider_protocol == Protocol::Anthropic {
                assert_eq!(
                    response["choices"][0]["message"]["content"],
                    "Sunny in Boston."
                );
                assert_eq!(response["choices"][0]["finish_reason"], "stop");
            } else {
                assert_eq!(response["content"][0]["text"], "Sunny in Boston.");
                assert_eq!(response["stop_reason"], "end_turn");
            }
        }
    }
    Ok(())
}

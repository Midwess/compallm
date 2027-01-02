use super::encode_from;
use crate::connection::{ChunkBuffer, ConnectionStorage};
use crate::router::handler::{
    decode_request::RetainedRequest, forward_request::Socket, protocol::RequestProtocol,
    request_scan::scan_request, select_provider::RequestEncoder,
};
use bytes::Bytes;
use codec::json::JsonEncoder;
use codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestEncoder;
use embedded_io_adapters::tokio_1::FromTokio;
use embedded_io_async::{Read, Write};
use http::HeaderMap;
use reqwless::{request::Method, response::Response};
use serde_json::{Value, json};
use std::io;
use tokio::{
    io::{AsyncWriteExt, duplex},
    net::{TcpListener, TcpStream},
};

#[tokio::test]
async fn anthropic_system_replays_before_messages_from_memory_and_disk() -> io::Result<()> {
    let user = "What's the weather in Boston?";
    let large_system = "Use Celsius. ".repeat(11000);
    let system_text = r#""Use \u0043elsius.""#;
    let system_blocks = format!(
        r#"[{{"type":"text","text":"{large_system}","cache_control":{{"type":"ephemeral"}}}}]"#
    );
    for (body, system, stream) in [
        (
            format!(
                r#"{{"system":{system_text},"max_tokens":64,"messages":[{{"role":"user","content":"{user}"}}],"model":"logical"}}"#
            ),
            json!("Use Celsius."),
            false,
        ),
        (
            format!(
                r#"{{"model":"logical","messages":[{{"role":"user","content":"{user}"}}],"system":{system_blocks},"max_tokens":64,"stream":true}}"#
            ),
            json!([{"type":"text","text":large_system}]),
            true,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut client = TcpStream::connect(listener.local_addr()?).await?;
        let (socket, peer) = listener.accept().await?;
        let (prefix, remaining) = body.as_bytes().split_at(9);
        let storage = ConnectionStorage::default();
        let mut connection = storage.open(
            socket,
            peer,
            http::Method::POST,
            "/v1/messages".into(),
            HeaderMap::new(),
            Bytes::copy_from_slice(prefix),
        );
        let (upload, receive) = duplex(4096);
        let mut upload = FromTokio::new(Box::new(upload) as Box<dyn Socket>);
        let protocol = RequestProtocol::Messages;
        let translate = async {
            let metadata = scan_request(&mut connection, &protocol, body.len())
                .await
                .map_err(io::Error::other)?;
            let retained = RetainedRequest::new(body.len(), metadata.system);
            assert!(retained.has_system());
            upload
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await?;
            encode_from(
                &mut connection,
                retained,
                &protocol,
                RequestEncoder::ChatCompletions(CompatibleOpenAIRequestEncoder::new(
                    JsonEncoder::new(),
                    Default::default(),
                )),
                "upstream",
                true,
                &mut ChunkBuffer::default(),
                &mut upload,
            )
            .await
            .map_err(io::Error::other)?;
            upload.write_all(b"0\r\n\r\n").await?;
            Ok::<_, io::Error>(())
        };
        let capture = async {
            let mut headers = [0; 4096];
            let mut receive = FromTokio::new(receive);
            let response = Response::read(&mut receive, Method::POST, &mut headers)
                .await
                .map_err(io::Error::other)?;
            let mut reader = response.body().reader();
            let mut payload = Vec::new();
            let mut window = [0; 4096];
            loop {
                let count = reader.read(&mut window).await.map_err(io::Error::other)?;
                if count == 0 {
                    break;
                }
                payload.extend_from_slice(&window[..count]);
            }
            serde_json::from_slice::<Value>(&payload).map_err(io::Error::other)
        };
        let (_, _, output) = tokio::try_join!(client.write_all(remaining), translate, capture)?;
        let mut expected = json!({
            "model":"upstream",
            "max_tokens":64,
            "messages":[{"role":"system","content":system},{"role":"user","content":user}]
        });
        if stream {
            expected["stream"] = true.into();
            expected["stream_options"] = json!({"include_usage":true});
        }
        assert_eq!(output, expected);
    }
    Ok(())
}

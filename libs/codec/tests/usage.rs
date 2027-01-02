#[allow(dead_code)]
#[path = "support/response.rs"]
mod response;

use codec::decoder::Decoder;
use codec::llm::text::component::{
    SSETextResponseComponent as Stream, TextResponseComponent as Text,
};
use codec::llm::text::protocol::{
    anthropic::response::{
        sse::AnthropicSseResponseEncoder,
        text::{AnthropicTextResponseDecoder, AnthropicTextResponseEncoder},
    },
    copenai::response::{
        sse::CompatibleOpenAISseResponseDecoder,
        text::{CompatibleOpenAITextResponseDecoder, CompatibleOpenAITextResponseEncoder},
    },
    gemini::response::{sse::GeminiSseResponseDecoder, text::GeminiTextResponseDecoder},
    openai_response::response::text::OpenAIResponseTextDecoder,
};
use serde_json::{Value, json};
use std::fmt::Debug;

/// Prompt, completion, cached, cache-write, and reasoning tokens.
type Counts = (u64, u64, u64, u64, Option<u64>);

const CHAT_USAGE: &str = r#"{"prompt_tokens":12000,"completion_tokens":50,"total_tokens":12050,"prompt_tokens_details":{"cached_tokens":4000,"cache_write_tokens":7000},"completion_tokens_details":{"reasoning_tokens":20}}"#;
const GEMINI_USAGE: &str = r#"{"promptTokenCount":100,"cachedContentTokenCount":60,"candidatesTokenCount":10,"thoughtsTokenCount":30,"toolUsePromptTokenCount":5,"totalTokenCount":145}"#;

fn json_usage<D>(decoder: D, body: &str) -> Counts
where
    D: for<'a> Decoder<Component<'a> = Text<&'a str>> + 'static,
    D::Error: Debug,
{
    let mut counts = None;
    response::decode(decoder, body.as_bytes(), 7, |component| {
        if let Text::Usage(usage) = component {
            counts = Some((
                usage.prompt_tokens,
                usage.completion_tokens,
                usage.cached_tokens(),
                usage.cache_write_tokens(),
                usage.reasoning_tokens(),
            ));
        }
    })
    .unwrap();
    counts.expect("usage")
}

fn stream_usage<D>(decoder: D, body: &str) -> Counts
where
    D: for<'a> Decoder<Component<'a> = Stream<&'a str>> + 'static,
    D::Error: Debug,
{
    let mut counts = None;
    response::decode(decoder, body.as_bytes(), 7, |component| {
        if let Some(usage) = component.usage() {
            counts = Some((
                usage.prompt_tokens,
                usage.completion_tokens,
                usage.cached_tokens(),
                usage.cache_write_tokens(),
                usage.reasoning_tokens(),
            ));
        }
    })
    .unwrap();
    counts.expect("usage")
}

#[test]
fn openai_usage_reports_cache_writes() {
    let expected = (12000, 50, 4000, 7000, Some(20));
    let chat = format!(
        r#"{{"id":"r","object":"chat.completion","created":1,"model":"m","choices":[{{"index":0,"message":{{"role":"assistant","content":"hi"}},"finish_reason":"stop"}}],"usage":{CHAT_USAGE}}}"#
    );
    assert_eq!(
        json_usage(CompatibleOpenAITextResponseDecoder::new(), &chat),
        expected
    );
    let stream = format!(
        "data: {}\n\ndata: {{\"id\":\"r\",\"created\":1,\"model\":\"m\",\"choices\":[],\"usage\":{CHAT_USAGE}}}\n\ndata: [DONE]\n\n",
        r#"{"id":"r","created":1,"model":"m","choices":[{"index":0,"delta":{"role":"assistant","content":"hi"},"finish_reason":"stop"}]}"#,
    );
    assert_eq!(
        stream_usage(CompatibleOpenAISseResponseDecoder::new(), &stream),
        expected
    );
    let responses = r#"{"id":"r","object":"response","created_at":1,"model":"m","status":"completed","output":[{"type":"message","id":"msg","status":"completed","role":"assistant","content":[{"type":"output_text","text":"hi","annotations":[]}]}],"usage":{"input_tokens":12000,"input_tokens_details":{"cached_tokens":4000,"cache_write_tokens":7000,"cache_write_tokens_details":{"ttl_30m_tokens":3000,"ttl_12h_tokens":4000}},"output_tokens":50,"output_tokens_details":{"reasoning_tokens":20},"total_tokens":12050}}"#;
    assert_eq!(
        json_usage(OpenAIResponseTextDecoder::new(), responses),
        expected
    );
}

#[test]
fn gemini_usage_counts_thoughts_as_output_and_keeps_cached_input() {
    let expected = (105, 40, 60, 0, Some(30));
    let body = format!(
        r#"{{"responseId":"r","modelVersion":"m","candidates":[{{"index":0,"content":{{"role":"model","parts":[{{"text":"hi"}}]}},"finishReason":"STOP"}}],"usageMetadata":{GEMINI_USAGE}}}"#
    );
    assert_eq!(
        json_usage(GeminiTextResponseDecoder::new(), &body),
        expected
    );
    assert_eq!(
        stream_usage(
            GeminiSseResponseDecoder::new(),
            &format!("data: {body}\n\n")
        ),
        expected
    );

    let mut chat = CompatibleOpenAITextResponseEncoder::new();
    let mut wire = Vec::new();
    response::decode(
        GeminiTextResponseDecoder::new(),
        body.as_bytes(),
        7,
        |mut part| {
            if let Text::Metadata(metadata) = &mut part {
                metadata.created = Some(1);
            }
            response::write_component(&mut chat, Some(&mut part), 11, &mut wire);
        },
    )
    .unwrap();
    response::write_component::<Text<&str>>(&mut chat, None, 11, &mut wire);
    let chat: Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(
        chat["usage"],
        json!({
            "prompt_tokens": 105,
            "completion_tokens": 40,
            "total_tokens": 145,
            "prompt_tokens_details": {"cached_tokens": 60, "cache_write_tokens": 0},
            "completion_tokens_details": {"reasoning_tokens": 30},
        })
    );
}

#[test]
fn incomplete_usage_is_calculated_from_the_reported_counts() {
    let chat = |usage: &str| {
        let body = format!(
            r#"{{"id":"r","object":"chat.completion","created":1,"model":"m","choices":[{{"index":0,"message":{{"role":"assistant","content":"hi"}},"finish_reason":"stop"}}],"usage":{usage}}}"#
        );
        json_usage(CompatibleOpenAITextResponseDecoder::new(), &body)
    };
    assert_eq!(
        chat(
            r#"{"prompt_tokens":32,"completion_tokens":9,"total_tokens":151,"prompt_tokens_details":{"cached_tokens":8},"completion_tokens_details":{"reasoning_tokens":110}}"#
        ),
        (32, 119, 8, 0, Some(110))
    );
    assert_eq!(
        chat(r#"{"prompt_tokens":3,"completion_tokens":2}"#),
        (3, 2, 0, 0, None)
    );

    let gemini = r#"{"responseId":"r","modelVersion":"m","candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"hi"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":10,"totalTokenCount":140}}"#;
    assert_eq!(
        json_usage(GeminiTextResponseDecoder::new(), gemini),
        (100, 40, 0, 0, Some(30))
    );

    let anthropic = r#"{"id":"r","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":50,"cache_read_input_tokens":5,"cache_creation":{"ephemeral_5m_input_tokens":3,"ephemeral_1h_input_tokens":4},"output_tokens_details":{"thinking_tokens":20}}}"#;
    assert_eq!(
        json_usage(AnthropicTextResponseDecoder::new(), anthropic),
        (22, 50, 5, 7, Some(20))
    );
}

#[test]
fn anthropic_clients_receive_cache_counts_outside_input() {
    let expected = json!({
        "input_tokens": 1000,
        "cache_creation_input_tokens": 7000,
        "cache_read_input_tokens": 4000,
        "output_tokens": 50,
        "output_tokens_details": {"thinking_tokens": 20},
    });
    let body = format!(
        r#"{{"id":"r","object":"chat.completion","created":1,"model":"m","choices":[{{"index":0,"message":{{"role":"assistant","content":"hi"}},"finish_reason":"stop"}}],"usage":{CHAT_USAGE}}}"#
    );
    let wire = response::transcode_with(
        CompatibleOpenAITextResponseDecoder::new(),
        AnthropicTextResponseEncoder::new(),
        body.as_bytes(),
        (7, 11),
    );
    let message: Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(message["usage"], expected);

    let stream = format!(
        "data: {}\n\ndata: {{\"id\":\"r\",\"created\":1,\"model\":\"m\",\"choices\":[],\"usage\":{CHAT_USAGE}}}\n\ndata: [DONE]\n\n",
        r#"{"id":"r","created":1,"model":"m","choices":[{"index":0,"delta":{"role":"assistant","content":"hi"},"finish_reason":"stop"}]}"#,
    );
    let wire = response::transcode_with(
        CompatibleOpenAISseResponseDecoder::new(),
        AnthropicSseResponseEncoder::new(),
        stream.as_bytes(),
        (7, 11),
    );
    let deltas: Vec<Value> = std::str::from_utf8(&wire)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str::<Value>(data).unwrap())
        .filter(|event| event["type"] == "message_delta")
        .collect();
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0]["delta"]["stop_reason"], "end_turn");
    assert_eq!(deltas[0]["usage"], expected);
}

#[test]
fn gemini_thoughts_and_grounding_are_not_charged_twice() {
    let usage = |grounding: &str, counts: &str| {
        let body = format!(
            r#"{{"responseId":"r","modelVersion":"m","candidates":[{{"index":0,"content":{{"role":"model","parts":[{{"text":"hi"}}]}},"finishReason":"STOP"{grounding}}}],"usageMetadata":{counts}}}"#
        );
        json_usage(GeminiTextResponseDecoder::new(), &body)
    };
    // The total shows that the candidates already include the thoughts.
    assert_eq!(
        usage(
            "",
            r#"{"promptTokenCount":100,"candidatesTokenCount":40,"thoughtsTokenCount":30,"totalTokenCount":140}"#
        ),
        (100, 40, 0, 0, Some(30))
    );
    let counts = r#"{"promptTokenCount":100,"candidatesTokenCount":10,"toolUsePromptTokenCount":50,"totalTokenCount":160}"#;
    let searched = r#","groundingMetadata":{"webSearchQueries":["forecast"]}"#;
    let maps =
        r#","groundingMetadata":{"groundingChunks":[{"maps":{"uri":"https://example.com"}}]}"#;
    let url_context =
        r#","groundingMetadata":{"groundingChunks":[{"web":{"uri":"https://example.com"}}]}"#;
    assert_eq!(usage(searched, counts), (100, 10, 0, 0, None));
    assert_eq!(usage(maps, counts), (100, 10, 0, 0, None));
    assert_eq!(usage(url_context, counts), (150, 10, 0, 0, None));

    // The grounding arrives one event before the usage.
    let stream = format!(
        "data: {{\"responseId\":\"r\",\"modelVersion\":\"m\",\"candidates\":[{{\"index\":0,\"content\":{{\"role\":\"model\",\"parts\":[{{\"text\":\"hi\"}}]}}{searched}}}]}}\n\ndata: {{\"candidates\":[{{\"index\":0,\"finishReason\":\"STOP\"}}],\"usageMetadata\":{counts}}}\n\n"
    );
    assert_eq!(
        stream_usage(GeminiSseResponseDecoder::new(), &stream),
        (100, 10, 0, 0, None)
    );
}

#[test]
fn longer_cache_writes_keep_their_lifetime() {
    let long_writes = |body: &str, anthropic: bool| {
        let mut writes = None;
        let mut read = |component: Text<&str>| {
            if let Text::Usage(usage) = component {
                let long = usage.long_cache_writes();
                writes = Some((long.one_hour, long.twelve_hours));
            }
        };
        if anthropic {
            response::decode(
                AnthropicTextResponseDecoder::new(),
                body.as_bytes(),
                7,
                &mut read,
            )
            .unwrap();
        } else {
            response::decode(
                OpenAIResponseTextDecoder::new(),
                body.as_bytes(),
                7,
                &mut read,
            )
            .unwrap();
        }
        writes
    };
    let anthropic = r#"{"id":"r","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":50,"cache_creation_input_tokens":7,"cache_creation":{"ephemeral_5m_input_tokens":3,"ephemeral_1h_input_tokens":4}}}"#;
    assert_eq!(long_writes(anthropic, true), Some((4, 0)));
    let responses = r#"{"id":"r","object":"response","created_at":1,"model":"m","status":"completed","output":[],"usage":{"input_tokens":12000,"input_tokens_details":{"cached_tokens":4000,"cache_write_tokens":7000,"cache_write_tokens_details":{"ttl_30m_tokens":3000,"ttl_12h_tokens":4000}},"output_tokens":50,"total_tokens":12050}}"#;
    assert_eq!(long_writes(responses, false), Some((0, 4000)));
}

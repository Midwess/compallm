#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::copenai::request::{
    CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestDecoderConfiguration,
    CompatibleOpenAIRequestEncoder,
};

#[test]
fn request_round_trip() {
    let body = br#"{
  "model": "gpt-4o",
  "messages": [
    {
      "role": "system",
      "content": "You are a helpful assistant."
    },
    {
      "role": "user",
      "content": "Can you check the weather and analyze the reasoning?"
    },
    {
      "role": "assistant",
      "content": "Let me check the weather for you.",
      "tool_calls": [
        {
          "id": "call_abc123",
          "type": "function",
          "function": {
            "name": "get_weather",
            "arguments": "{\"location\": \"Boston, MA\"}"
          }
        }
      ],
      "reasoning": "Thinking process summary...",
      "reasoning_content": "Detailed thinking content...",
      "reasoning_details": [
        {
          "type": "summary",
          "summary": "Step 1: Parse user location. Step 2: Call weather tool.",
          "id": "detail_01",
          "format": "text",
          "index": 0
        },
        {
          "type": "text",
          "text": "Internal token reasoning block.",
          "signature": "sig_xyz789"
        },
        {
          "type": "encrypted",
          "data": "base64_encoded_encrypted_reasoning_data_here=="
        }
      ]
    },
    {
      "role": "tool",
      "content": "{\"temperature\": 72, \"condition\": \"Sunny\"}",
      "tool_call_id": "call_abc123"
    }
  ],
  "tools": [
    {
      "type": "function",
      "function": {
        "name": "get_weather",
        "description": "Get the current weather for a given location.",
        "parameters": "{\"type\": \"object\", \"properties\": {\"location\": {\"type\": \"string\"}}, \"required\": [\"location\"]}",
        "strict": true
      }
    }
  ],
  "tool_choice": "auto",
  "parallel_tool_calls": true,
  "max_completion_tokens": 1500,
  "top_p": 1.0,
  "stop": [
    "<|endoftext|>",
    "User:"
  ],
  "response_format": {
    "type": "json_schema",
    "json_schema": {
      "name": "weather_response",
      "description": "Schema for weather output",
      "strict": true,
      "schema": "{\"type\": \"object\", \"properties\": {\"temp\": {\"type\": \"number\"}}, \"required\": [\"temp\"]}"
    }
  },
  "reasoning": {"max_tokens": 1024},
  "stream": true,
  "stream_options": {
    "include_usage": true
  },
  "top_k": 50,
  "provider": {
    "require_parameter": true
  }
}"#;
    let mut request: serde_json::Value = serde_json::from_slice(body).unwrap();
    for path in [
        "/tools/0/function/parameters",
        "/response_format/json_schema/schema",
    ] {
        let field = request.pointer_mut(path).unwrap();
        *field = serde_json::from_str(field.as_str().unwrap()).unwrap();
    }
    request["max_tokens"] = request["max_completion_tokens"].clone();
    let wire = serde_json::to_vec_pretty(&request).unwrap();
    let limit = request
        .as_object_mut()
        .unwrap()
        .remove("max_completion_tokens")
        .unwrap();
    request["max_tokens"] = limit;
    let provider = request["provider"].as_object_mut().unwrap();
    let require_parameters = provider.remove("require_parameter").unwrap();
    provider.insert("require_parameters".into(), require_parameters);
    let decoder = || {
        CompatibleOpenAIRequestDecoder::with_configuration(
            JsonDecoder::new(),
            CompatibleOpenAIRequestDecoderConfiguration {
                allow_matching_token_limit_aliases: true,
            },
        )
    };
    request_profile::round_trip_with_expected(
        "copenai",
        &wire,
        decoder(),
        CompatibleOpenAIRequestEncoder::new(JsonEncoder::new(), Default::default()),
        17,
        &request,
    );
    request_profile::assert_fragmented_matches(&wire, decoder);
}

#[test]
fn request_round_trip_with_reasoning_configuration() {
    let body = br#"{"model":"gpt-4o","messages":[{"role":"user","content":"Can you check the weather and analyze the reasoning?"}],"reasoning":{"max_tokens":1024}}"#;
    request_profile::round_trip(
        "copenai reasoning configuration",
        body,
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        CompatibleOpenAIRequestEncoder::new(JsonEncoder::new(), Default::default()),
        3,
    );
}

#[test]
fn reasoning_enablement_and_effort_translate_across_request_protocols() {
    use codec::llm::text::protocol::{
        anthropic::request::AnthropicRequestDecoder, gemini::request::GeminiRequestDecoder,
        ollama::request::OllamaRequestDecoder,
        openai_completion::request::OpenAICompletionRequestDecoder,
        openai_response::request::OpenAIResponseRequestDecoder,
    };
    use serde_json::json;

    for level in ["none", "low", "medium", "high"] {
        let enabled = level != "none";
        let chat = json!({
            "model":"test", "messages":[{"role":"user","content":WEATHER_QUESTION}],
            "max_completion_tokens":512, "reasoning_effort":level,
        });
        let anthropic_reasoning = if enabled {
            json!({"output_config":{"effort":level}})
        } else {
            json!({"thinking":{"type":"disabled"}})
        };
        let mut anthropic = json!({
            "model":"test", "messages":chat["messages"], "max_tokens":512,
        });
        anthropic
            .as_object_mut()
            .unwrap()
            .extend(anthropic_reasoning.as_object().unwrap().clone());
        let responses = json!({
            "model":"test", "input":[{"role":"user","content":WEATHER_QUESTION}],
            "max_output_tokens":512, "reasoning":{"effort":level},
        });
        let gemini = json!({
            "contents":[{"role":"user","parts":[{"text":WEATHER_QUESTION}]}],
            "generationConfig":{"maxOutputTokens":512,"thinkingConfig":gemini_reasoning(level)},
        });
        let ollama = json!({
            "model":"test","messages":chat["messages"],"options":{"num_predict":512},
            "think":ollama_reasoning(level), "stream":false,
        });
        assert_reasoning_targets(
            "compatible Chat",
            chat.clone(),
            || CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
            level,
            false,
            None,
        );
        assert_reasoning_targets(
            "OpenAI Chat",
            chat,
            || OpenAICompletionRequestDecoder::new(JsonDecoder::new()),
            level,
            false,
            None,
        );
        assert_reasoning_targets(
            "OpenAI Responses",
            responses,
            || OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
            level,
            false,
            None,
        );
        assert_reasoning_targets(
            "Anthropic",
            anthropic,
            || AnthropicRequestDecoder::new(JsonDecoder::new()),
            level,
            !enabled,
            None,
        );
        assert_reasoning_targets(
            "Gemini",
            gemini,
            || GeminiRequestDecoder::new(JsonDecoder::new(), "test"),
            level,
            !enabled,
            None,
        );
        assert_reasoning_targets(
            "Ollama",
            ollama,
            || OllamaRequestDecoder::new(JsonDecoder::new()),
            level,
            !enabled,
            Some(false),
        );
    }
}

const WEATHER_QUESTION: &str = "What's the weather in Boston?";

fn gemini_reasoning(level: &str) -> serde_json::Value {
    if level == "none" {
        serde_json::json!({"thinkingBudget":0})
    } else {
        serde_json::json!({"thinkingLevel":level.to_ascii_uppercase()})
    }
}

fn ollama_reasoning(level: &str) -> serde_json::Value {
    if level == "none" {
        serde_json::json!(false)
    } else {
        serde_json::json!(level)
    }
}

fn assert_reasoning_targets<D>(
    source: &str,
    body: serde_json::Value,
    decoder: impl Fn() -> D,
    level: &str,
    explicit_disabled: bool,
    stream: Option<bool>,
) where
    D: for<'a> codec::decoder::Decoder<
            Component<'a> = codec::llm::text::component::TextRequestComponent<&'a str>,
        > + 'static,
    D::Error: std::fmt::Debug,
{
    use codec::llm::text::protocol::{
        anthropic::request::AnthropicRequestEncoder, gemini::request::GeminiRequestEncoder,
        ollama::request::OllamaRequestEncoder,
        openai_completion::request::OpenAICompletionRequestEncoder,
        openai_response::request::OpenAIResponseRequestEncoder,
    };
    use serde_json::json;

    let wire = serde_json::to_vec(&body).unwrap();
    request_profile::assert_fragmented_matches(&wire, &decoder);
    let enabled = level != "none";
    let messages = json!([{"role":"user","content":WEATHER_QUESTION}]);
    macro_rules! check {
        ($encoder:ident, $expected:expr) => {{
            let mut expected = $expected;
            if let Some(stream) = stream {
                expected["stream"] = json!(stream);
            }
            request_profile::round_trip_with_expected(
                &format!("{source} to {}", stringify!($encoder)),
                &wire,
                decoder(),
                $encoder::new(JsonEncoder::new(), Default::default()),
                4 + usize::from(stream.is_some()),
                &expected,
            );
        }};
    }
    let reasoning = if explicit_disabled {
        json!({"enabled":false})
    } else {
        json!({"effort":level})
    };
    check!(
        CompatibleOpenAIRequestEncoder,
        json!({"model":"test","messages":messages,"max_tokens":512,"reasoning":reasoning})
    );
    check!(
        OpenAICompletionRequestEncoder,
        json!({"model":"test","messages":messages,"max_completion_tokens":512,"reasoning_effort":level})
    );
    check!(
        OpenAIResponseRequestEncoder,
        json!({"model":"test","input":messages,"max_output_tokens":512,"reasoning":{"effort":level}})
    );
    let mut anthropic = json!({"model":"test","messages":messages,"max_tokens":512,"thinking":{"type":if enabled { "adaptive" } else { "disabled" }}});
    if enabled {
        anthropic["output_config"] = json!({"effort":level});
    }
    check!(AnthropicRequestEncoder, anthropic);
    check!(
        OllamaRequestEncoder,
        json!({"model":"test","messages":messages,"options":{"num_predict":512},"think":ollama_reasoning(level)})
    );
    request_profile::round_trip_with_expected(
        &format!("{source} to Gemini"),
        &wire,
        decoder(),
        GeminiRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4 + usize::from(stream.is_some()),
        &json!({"contents":[{"role":"user","parts":[{"text":WEATHER_QUESTION}]}],"generationConfig":{"maxOutputTokens":512,"thinkingConfig":gemini_reasoning(level)}}),
    );
}

#[path = "support/response.rs"]
mod response;

use codec::llm::text::protocol::copenai::response::{sse::*, text::*};

const COMPAT_JSON: &[u8] = br#"{"object":"chat.completion","id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"message":{"role":"assistant","content":"caf\u00e9\n","reasoning_details":[{"type":"reasoning.summary","summary":"brief"},{"type":"reasoning.text","text":"analysis","signature":"sig"},{"type":"reasoning.encrypted","data":"opaque"}],"reasoning":"brief","reasoning_content":"analysis"},"finish_reason":"stop","logprobs":{"content":[{"token":"hello","logprob":-0.5}]},"native_finish_reason":"end_turn"},{"index":1,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":1}"}}]},"finish_reason":"tool_calls"},{"index":2,"message":{"role":"assistant","content":null,"refusal":"Cannot answer."},"finish_reason":"content_filter"},{"index":3,"message":{"role":"assistant","content":null,"audio":{"id":"audio_1","data":"SGVsbG8=","transcript":"Hello","expires_at":123}},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,"prompt_tokens_details":{"cached_tokens":1},"completion_tokens_details":{"reasoning_tokens":1},"is_byok":false,"cost":0.001,"cost_details":{"upstream_inference_cost":0.001}},"system_fingerprint":"fp_1","service_tier":"default"}"#;

const CHAT_ERROR: &[u8] = br#"{"error":{"code":429,"message":"busy"}}"#;

#[test]
fn json_response_round_trip() {
    response::json_roundtrip::<
        CompatibleOpenAITextResponseDecoder,
        CompatibleOpenAITextResponseEncoder,
    >(COMPAT_JSON, CHAT_ERROR);
}
const COMPAT_SSE: &str = concat!(
    r#"data: {"id":"gen_1","created":1,"model":"demo","choices":[{"index":0,"delta":{"audio":{"id":"audio_1","data":"SGVs","expires_at":123,"transcript":"Hel"}}}]}"#,
    "\n\n",
    r#"data: {"id":"gen_1","created":1,"model":"demo","choices":[{"index":0,"delta":{"audio":{"data":"bG8=","transcript":"lo"}}}]}"#,
    "\n\n",
    r#"data: {"id":"gen_1","created":1,"model":"demo","choices":[{"index":1,"delta":{"annotations":[{"type":"url_citation","url_citation":{"start_index":0,"end_index":5,"url":"https://example.com","title":"Source"}}]}}]}"#,
    "\n\n",
    r#"data: {"id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":"}}],"reasoning_details":[{"type":"reasoning.summary","summary":"brief"},{"type":"reasoning.text","text":"analysis","signature":"sig"},{"type":"reasoning.encrypted","data":"opaque"}],"role":"assistant","content":"Checking. ","reasoning":"brief","reasoning_content":"analysis"}}]}"#,
    "\n\n",
    r#"data: {"id":"gen_1","created":1,"model":"demo","provider":"example","system_fingerprint":"fp_1","service_tier":"default","choices":[{"index":1,"delta":{"role":"assistant","refusal":"Cannot answer."},"finish_reason":"content_filter","native_finish_reason":"refusal","logprobs":{"refusal":[]}}]}"#,
    "\n\n",
    r#"data: {"id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,"prompt_tokens_details":{"cached_tokens":1},"completion_tokens_details":{"reasoning_tokens":1},"is_byok":false,"cost":0.001,"cost_details":{"upstream_inference_cost":0.001}}}"#,
    "\n\n",
);

const CHAT_STOP: &str = "data: [DONE]\n\n";

const CHAT_SSE_ERROR: &str = "data: {\"id\":\"chat_1\",\"created\":1,\"model\":\"demo\",\"choices\":[],\"error\":{\"code\":429,\"message\":\"busy\"}}\n\n";

#[test]
fn sse_response_round_trip() {
    response::sse_roundtrip::<CompatibleOpenAISseResponseDecoder, CompatibleOpenAISseResponseEncoder>(
        COMPAT_SSE,
        CHAT_STOP,
        CHAT_SSE_ERROR,
        429,
    );
    use codec::llm::text::component::Collection;

    let events = response::events::<CompatibleOpenAISseResponseDecoder>(
        format!("{COMPAT_SSE}{CHAT_STOP}").as_bytes(),
        1,
    )
    .unwrap();
    let Some(Collection::Single(first)) = events[0].choices() else {
        panic!("expected an audio-only choice");
    };
    assert!(first.output.content.is_none());
    let audio: serde_json::Value =
        serde_json::from_str(first.output.audio.as_ref().unwrap().as_ref()).unwrap();
    assert_eq!(audio["id"], "audio_1");
    assert_eq!(audio["data"], "SGVs");

    let Some(Collection::Single(second)) = events[1].choices() else {
        panic!("expected the next audio choice");
    };
    assert!(second.output.audio.is_some());
    let Some(Collection::Single(citation)) = events[2].choices() else {
        panic!("expected an annotation-only choice");
    };
    assert!(citation.output.content.is_none());
    assert!(citation.output.annotations.is_some());
}

#[test]
fn chat_replaces_inline_and_trailing_usage_with_one_final_chunk() {
    use serde_json::{Value, json};

    let trailing = concat!(
        r#"data: {"id":"gen_1","created":1,"model":"demo","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":3,"total_tokens":6}}"#,
        "\n\n",
    );
    let upstream = format!("{COMPAT_SSE}{trailing}{CHAT_STOP}");
    for window in response::WINDOWS {
        let wire = response::transcode_with(
            CompatibleOpenAISseResponseDecoder::new(),
            CompatibleOpenAISseResponseEncoder::new().with_stream_usage(true),
            upstream.as_bytes(),
            window,
        );
        let wire = std::str::from_utf8(&wire).unwrap();
        let events = wire.strip_suffix(CHAT_STOP).unwrap();
        let chunks: Vec<Value> = events
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|json| serde_json::from_str(json).unwrap())
            .collect();
        let (usage, choices) = chunks.split_last().unwrap();
        assert!(choices.iter().all(|chunk| chunk.get("usage").is_none()));
        assert_eq!(choices.len(), 6);
        assert_eq!(
            choices.last().unwrap()["choices"][0]["finish_reason"],
            "tool_calls"
        );
        assert_eq!(usage["choices"], json!([]));
        assert_eq!(usage["usage"]["total_tokens"], 6);
        assert_eq!(
            usage["usage"]["prompt_tokens_details"],
            json!({"cached_tokens": 1})
        );
        assert_eq!(
            usage["usage"]["completion_tokens_details"],
            json!({"reasoning_tokens": 1})
        );
    }
}

#[test]
fn sse_finish_reason_at_clean_eof_completes_anthropic_stream() {
    use codec::encoder::Encoder;
    use codec::llm::text::component::{Collection, SSETextResponseComponent};
    use codec::llm::text::protocol::anthropic::response::sse::{
        AnthropicSseResponseDecoder, AnthropicSseResponseEncoder,
    };

    let text_stream = concat!(
        "data: ",
        r#"{"id":"weather","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","content":"Sunny in Boston."}}]}"#,
        "\n\n",
        "data: ",
        r#"{"id":"weather","created":1,"model":"demo","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
        "\n\n",
        "data: ",
        r#"{"id":"weather","created":1,"model":"demo","choices":[],"usage":{"prompt_tokens":5,"completion_tokens":4,"total_tokens":9}}"#,
        "\n\n",
    );
    let tool_stream = concat!(
        r#"data: {"id":"weather","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_boston","type":"function","function":{"name":"weather","arguments":""}}]}}]}"#,
        "\n\n",
        r#"data: {"id":"weather","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"type":"function","function":{"arguments":"{\"city\":\"Boston\"}"}}]}}]}"#,
        "\n\n",
        r#"data: {"id":"weather","created":1,"model":"demo","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
        "\n\n",
    );
    for (source, finish_reason) in [(text_stream, "stop"), (tool_stream, "tool_calls")] {
        for (read_size, write_size) in response::WINDOWS {
            let mut wire = Vec::new();
            let mut encoder = AnthropicSseResponseEncoder::new();
            response::decode(
                CompatibleOpenAISseResponseDecoder::new().allow_eof_after_finish_reason(),
                source.as_bytes(),
                read_size,
                |mut component| {
                    response::write_component(
                        &mut encoder,
                        Some(&mut component),
                        write_size,
                        &mut wire,
                    );
                },
            )
            .unwrap();
            response::write_component(
                &mut encoder,
                None::<&mut SSETextResponseComponent<&str>>,
                write_size,
                &mut wire,
            );
            <AnthropicSseResponseEncoder as Encoder<SSETextResponseComponent<&str>>>::finish(
                encoder,
            )
            .unwrap();

            let events = response::events::<AnthropicSseResponseDecoder>(&wire, read_size).unwrap();
            assert!(events.iter().any(|event| matches!(
                event.choices(),
                Some(Collection::Single(choice)) if choice.finish_reason.as_deref() == Some(finish_reason)
            )));
            if finish_reason == "stop" {
                assert!(
                    events
                        .iter()
                        .any(|event| event.usage().is_some_and(|usage| usage.total_tokens == 9))
                );
            } else {
                assert!(events.iter().any(|event| matches!(
                    event.choices(),
                    Some(Collection::Single(choice)) if matches!(
                        &choice.output.tool_calls,
                        Some(Collection::Single(call)) if call.arguments.as_deref() == Some(r#"{"city":"Boston"}"#)
                    )
                )));
            }
        }
    }
}

#[test]
fn sse_eof_requires_complete_events_and_finished_choices() {
    let chunk = |choices: &str| {
        format!(
            "data: {{\"id\":\"weather\",\"created\":1,\"model\":\"demo\",\"choices\":{choices}}}\n\n"
        )
    };
    let first =
        chunk(r#"[{"index":0,"delta":{"content":"Sunny in Boston."},"finish_reason":"stop"}]"#);
    let unfinished = chunk(
        r#"[{"index":0,"delta":{"content":"Sunny"}},{"index":1,"delta":{"content":"Clear"},"finish_reason":"length"}]"#,
    );
    let active = chunk(r#"[{"index":0,"delta":{"content":" in Boston."}}]"#);
    let aborted = chunk(r#"[{"index":0,"delta":{},"finish_reason":"abort"}]"#);

    for read_size in [1, 17, 4096] {
        for source in [
            String::new(),
            unfinished.clone(),
            aborted.clone(),
            format!("{first}{active}"),
            format!("{first}data: [DO"),
            first[..first.len() - 1].into(),
        ] {
            assert!(
                matches!(
                    response::decode(
                        CompatibleOpenAISseResponseDecoder::new().allow_eof_after_finish_reason(),
                        source.as_bytes(),
                        read_size,
                        |_| {},
                    ),
                    Err(SseResponseDecodeError::IncompleteStream)
                ),
                "unexpected completion for {source:?} with read size {read_size}"
            );
        }
        response::decode(
            CompatibleOpenAISseResponseDecoder::new().allow_eof_after_finish_reason(),
            format!("{unfinished}{first}").as_bytes(),
            read_size,
            |_| {},
        )
        .unwrap();
    }
}

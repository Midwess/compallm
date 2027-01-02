#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::anthropic::request::{
    AnthropicRequestDecoder, AnthropicRequestEncoder,
};

const REQUEST: &[u8] = br#"{
  "model": "claude-sonnet-4-6",
  "system": "You are a helpful assistant.",
  "messages": [
    {
      "role": "user",
      "content": "Can you check the weather and analyze the reasoning?"
    },
    {
      "role": "assistant",
      "content": [
        {"type":"thinking","thinking":"Parse the location and call the weather tool.","signature":"sig_xyz789"},
        {"type":"redacted_thinking","data":"opaque_weather_reasoning"},
        {"type":"text","text":"Let me check the weather for you."},
        {"type":"tool_use","id":"toolu_abc123","name":"get_weather","input":{"location":"Boston, MA"}},
        {"type":"tool_use","id":"toolu_def456","name":"get_forecast","input":{"location":"Boston, MA"}}
      ]
    },
    {
      "role": "user",
      "content": [{"type":"tool_result","tool_use_id":"toolu_abc123","content":[
        {"type":"text","text":"Temperature: 72\u00b0F"},
        {"type":"text","text":"Condition: Sunny"}
      ]},{"type":"tool_result","tool_use_id":"toolu_def456","content":"Sunny tomorrow"},
      {"type":"text","text":"Should I bring a jacket?"}]
    }
  ],
  "tools": [{
    "name":"get_weather",
    "description":"Get the current weather for a given location.",
    "input_schema":{"type":"object","properties":{"location":{"type":"string"}},"required":["location"]},
    "strict":true
  },{
    "name":"get_forecast",
    "input_schema":{"type":"object"}
  }],
  "tool_choice":{"type":"auto","disable_parallel_tool_use":false},
  "thinking":{"type":"adaptive","display":"omitted"},
  "max_tokens": 1500,
  "top_p": 1.0,
  "top_k": 50,
  "output_config":{"effort":"high","format":{"type":"json_schema","schema":{"type":"object","properties":{"temp":{"type":"number"}},"required":["temp"]}}},
  "stop_sequences": [
    "<|endoftext|>",
    "User:"
  ],
  "stream": true
}"#;

#[test]
fn request_round_trip() {
    request_profile::round_trip_with_expected(
        "anthropic",
        REQUEST,
        AnthropicRequestDecoder::new(JsonDecoder::new()),
        AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default()),
        18,
        &expected_request(),
    );
}

#[test]
fn between_tools_and_cache_directives_round_trip() {
    let body = br#"{
      "model":"claude-sonnet-4-6",
      "max_tokens":1024,
      "thinking":{"type":"between_tools","display":"updates"},
      "cache_control":{"type":"ephemeral","ttl":"1h"},
      "system":[{"type":"text","text":"Answer briefly.","cache_control":{"type":"ephemeral","ttl":"1h"}}],
      "messages":[{"role":"user","content":[{"type":"text","text":"What's the weather in Boston?","cache_control":{"type":"ephemeral"}}]}],
      "tools":[{"name":"get_weather","input_schema":{"type":"object"},"cache_control":{"type":"ephemeral"}}]
    }"#;
    let decoder = || AnthropicRequestDecoder::new(JsonDecoder::new());
    request_profile::round_trip(
        "Anthropic cache and thinking settings",
        body,
        decoder(),
        AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default()),
        7,
    );
    request_profile::assert_fragmented_matches(body, decoder);
    request_profile::round_trip_with_expected(
        "Anthropic cache and thinking settings to Chat",
        body,
        decoder(),
        codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestEncoder::new(
            JsonEncoder::new(),
            Default::default(),
        ),
        7,
        &serde_json::json!({
            "model":"claude-sonnet-4-6",
            "max_tokens":1024,
            "messages":[
                {"role":"system","content":[{"type":"text","text":"Answer briefly."}]},
                {"role":"user","content":[{"type":"text","text":"What's the weather in Boston?"}]}
            ],
            "tools":[{"type":"function","function":{"name":"get_weather","parameters":{"type":"object"}}}]
        }),
    );
}

#[test]
fn system_index_can_replay_late_or_early_values_across_input_windows() {
    use codec::decoder::{Decoder, DecoderStatus};
    use codec::llm::text::component::{Role, TextRequestComponent};
    use codec::llm::text::protocol::anthropic::request::AnthropicSystemDecoder;

    let messages =
        r#"[ {"role":"user","content":"Boston weather; the string \"system\" is not a field."} ]"#;
    let text = r#""Answer in \u0043elsius.""#;
    let blocks = r#"[ {"type":"text","text":"Be brief.","cache_control":{"type":"ephemeral"}} ]"#;
    for (body, raw_system) in [
        (
            format!(
                r#"{{"syst\u0065m": {text}, "model":"demo","max_tokens":32,"messages": {messages}}}"#
            ),
            text,
        ),
        (
            format!(
                r#"{{"messages": {messages}, "max_tokens":32, "system" : {blocks}, "model":"demo"}}"#
            ),
            blocks,
        ),
    ] {
        for window in [1, 17, 4096] {
            let mut decoder = AnthropicRequestDecoder::new(JsonDecoder::new()).with_system_index();
            let mut original = None;
            let mut chunks = body.as_bytes().chunks(window).peekable();
            'read: while let Some(mut input) = chunks.next() {
                let eof = chunks.peek().is_none();
                loop {
                    match decoder.next(&mut input, eof).unwrap() {
                        DecoderStatus::Component(component) => {
                            if matches!(&component, TextRequestComponent::Message(message) if message.role == Role::System)
                            {
                                assert!(original.replace(component.into_owned()).is_none());
                            }
                        }
                        DecoderStatus::NeedInput => break,
                        DecoderStatus::Finished => break 'read,
                    }
                }
            }
            let system = decoder.system_location().unwrap();
            decoder.finish().unwrap();
            assert_eq!(&body[system.value_range()], raw_system);
            assert!(body[system.messages_start()..].starts_with(messages));
            let original = original.unwrap();
            response::decode(
                AnthropicSystemDecoder::default(),
                raw_system.as_bytes(),
                window,
                |component| {
                    assert_eq!(component.into_owned(), original);
                },
            )
            .unwrap();
        }
    }
}

fn expected_request() -> serde_json::Value {
    let mut request: serde_json::Value = serde_json::from_slice(REQUEST).unwrap();
    let messages = request["messages"].as_array_mut().unwrap();
    let follow_up = messages[2]["content"]
        .as_array_mut()
        .unwrap()
        .pop()
        .unwrap();
    messages.push(serde_json::json!({"role":"user","content":[follow_up]}));
    request
}

#[test]
fn assistant_history_translates_between_anthropic_and_compatible_openai() {
    use codec::llm::text::protocol::copenai::request::{
        CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestEncoder,
    };

    let native = br#"{"model":"model","max_tokens":256,"messages":[{"role":"assistant","content":[
        {"type":"thinking","thinking":"Check both days.","signature":"sig"},
        {"type":"redacted_thinking","data":"opaque"},
        {"type":"text","text":"I'll check both."},
        {"type":"tool_use","id":"today","name":"weather","input":{"day":"today"}},
        {"type":"tool_use","id":"tomorrow","name":"weather","input":{"day":"tomorrow"}}
    ]}],"tools":[{"name":"weather","input_schema":{"type":"object"}}]}"#;
    let compatible = br#"{"model":"model","max_tokens":256,"messages":[{"role":"assistant","content":"I'll check both.",
        "reasoning_details":[
            {"type":"reasoning.text","text":"Check both days.","signature":"sig","format":"anthropic-claude-v1"},
            {"type":"reasoning.encrypted","data":"opaque","format":"anthropic-claude-v1"}
        ],"tool_calls":[
            {"id":"today","type":"function","function":{"name":"weather","arguments":"{\"day\":\"today\"}"}},
            {"id":"tomorrow","type":"function","function":{"name":"weather","arguments":"{\"day\":\"tomorrow\"}"}}
        ]}],"tools":[{"type":"function","function":{"name":"weather","parameters":{"type":"object"}}}]}"#;
    request_profile::round_trip_with_expected(
        "Anthropic to compatible OpenAI assistant history",
        native,
        AnthropicRequestDecoder::new(JsonDecoder::new()),
        CompatibleOpenAIRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
        &serde_json::from_slice(compatible).unwrap(),
    );
    let mut indexed: serde_json::Value = serde_json::from_slice(compatible).unwrap();
    indexed["messages"][0]["reasoning_details"][0]["index"] = 0.into();
    indexed["messages"][0]["reasoning_details"][1]["index"] = 1.into();
    request_profile::round_trip_with_expected(
        "compatible OpenAI to Anthropic indexed assistant history",
        &serde_json::to_vec(&indexed).unwrap(),
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
        &serde_json::from_slice(native).unwrap(),
    );
}

#[test]
fn chat_history_preserves_tool_calls_with_null_and_text_block_content() {
    use codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestDecoder;

    let body = br#"{
      "model":"test-openai", "max_tokens":512,
      "messages":[
        {"role":"user","content":"What is the weather in Boston?"},
        {"role":"assistant","content":[{"type":"text","text":"I'll check Boston."},{"type":"text","text":"Then I'll check tomorrow."}],"tool_calls":[{"id":"call_today","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Boston\"}"}}]},
        {"role":"tool","tool_call_id":"call_today","content":"Sunny"},
        {"role":"assistant","content":null,"tool_calls":[{"id":"call_tomorrow","type":"function","function":{"name":"get_forecast","arguments":"{\"city\":\"Boston\"}"}}]},
        {"role":"tool","tool_call_id":"call_tomorrow","content":"Rain"}
      ]
    }"#;
    let decoder = || CompatibleOpenAIRequestDecoder::new(JsonDecoder::new());
    request_profile::assert_fragmented_matches(body, decoder);
    request_profile::round_trip_with_expected(
        "Chat tool-call history to Anthropic",
        body,
        decoder(),
        AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default()),
        7,
        &serde_json::json!({
            "model":"test-openai", "max_tokens":512,
            "messages":[
                {"role":"user","content":"What is the weather in Boston?"},
                {"role":"assistant","content":[
                    {"type":"text","text":"I'll check Boston."},
                    {"type":"text","text":"Then I'll check tomorrow."},
                    {"type":"tool_use","id":"call_today","name":"get_weather","input":{"city":"Boston"}}
                ]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"call_today","content":"Sunny"}]},
                {"role":"assistant","content":[{"type":"tool_use","id":"call_tomorrow","name":"get_forecast","input":{"city":"Boston"}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"call_tomorrow","content":"Rain"}]}
            ]
        }),
    );
}

#[test]
fn string_tool_result_round_trip() {
    let body = br#"{"model":"claude-sonnet-4-6","max_tokens":1500,"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_abc123","content":"Condition: Sunny"}]}]}"#;
    request_profile::round_trip(
        "anthropic string tool result",
        body,
        AnthropicRequestDecoder::new(JsonDecoder::new()),
        AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default()),
        3,
    );
}

#[test]
fn mixed_anthropic_turn_encodes_as_separate_compatible_openai_messages() {
    use codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestEncoder;

    let body = br#"{
      "model":"claude-sonnet-4-6","max_tokens":256,
      "messages":[{"role":"user","content":[
        {"type":"tool_result","tool_use_id":"call_today","content":"Sunny"},
        {"type":"tool_result","tool_use_id":"call_tomorrow","content":"Rain"},
        {"type":"text","text":"Should I bring a jacket?"},
        {"type":"text","text":"Keep the answer short."}
      ]}]
    }"#;
    let expected = serde_json::json!({
        "model": "claude-sonnet-4-6",
        "max_tokens": 256,
        "messages": [
            {"role":"tool","tool_call_id":"call_today","content":"Sunny"},
            {"role":"tool","tool_call_id":"call_tomorrow","content":"Rain"},
            {"role":"user","content":[
                {"type":"text","text":"Should I bring a jacket?"},
                {"type":"text","text":"Keep the answer short."}
            ]}
        ]
    });
    request_profile::round_trip_with_expected(
        "mixed Anthropic turn to compatible OpenAI",
        body,
        AnthropicRequestDecoder::new(JsonDecoder::new()),
        CompatibleOpenAIRequestEncoder::new(JsonEncoder::new(), Default::default()),
        5,
        &expected,
    );
    request_profile::assert_fragmented_matches(body, || {
        AnthropicRequestDecoder::new(JsonDecoder::new())
    });
}

#[test]
fn system_blocks_and_omitted_tool_result_content_translate() {
    use codec::llm::text::protocol::copenai::request::{
        CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestEncoder,
    };

    let native = br#"{"model":"model","max_tokens":256,
        "system":[{"type":"text","text":"Use Celsius."},{"type":"text","text":"Be brief."}],
        "messages":[{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"weather","is_error":true}
        ]}]}"#;
    let compatible = br#"{"model":"model","max_tokens":256,"messages":[
        {"role":"system","content":[{"type":"text","text":"Use Celsius."},{"type":"text","text":"Be brief."}]},
        {"role":"tool","tool_call_id":"weather","content":""}
    ]}"#;
    request_profile::round_trip_with_expected(
        "Anthropic system blocks and empty tool result to compatible OpenAI",
        native,
        AnthropicRequestDecoder::new(JsonDecoder::new()),
        CompatibleOpenAIRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
        &serde_json::from_slice(compatible).unwrap(),
    );
    let mut expected: serde_json::Value = serde_json::from_slice(native).unwrap();
    let result = expected["messages"][0]["content"][0]
        .as_object_mut()
        .unwrap();
    result.remove("is_error");
    result.insert("content".into(), "".into());
    request_profile::round_trip_with_expected(
        "compatible OpenAI system blocks to Anthropic",
        compatible,
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
        &expected,
    );
    request_profile::assert_fragmented_matches(native, || {
        AnthropicRequestDecoder::new(JsonDecoder::new())
    });
}

#[test]
fn compatible_openai_tool_messages_encode_as_one_anthropic_user_turn() {
    use codec::llm::text::protocol::anthropic::request::AnthropicRequestEncoderConfiguration;
    use codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestDecoder;

    let body = br#"{"model":"gpt-4o","max_completion_tokens":1500,"messages":[{"role":"tool","tool_call_id":"call_today","content":"Sunny"},{"role":"tool","tool_call_id":"call_tomorrow","content":"Rain"}]}"#;
    let expected = serde_json::json!({
        "model": "claude-sonnet-4-6",
        "max_tokens": 1500,
        "messages": [{"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "call_today", "content": "Sunny"},
            {"type": "tool_result", "tool_use_id": "call_tomorrow", "content": "Rain"}
        ]}]
    });
    request_profile::round_trip_with_expected(
        "compatible OpenAI to Anthropic tool results",
        body,
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        AnthropicRequestEncoder::new(
            JsonEncoder::new(),
            AnthropicRequestEncoderConfiguration {
                model: Some("claude-sonnet-4-6"),
                ..Default::default()
            },
        ),
        4,
        &expected,
    );
}

#[test]
fn fragmented_request_round_trip() {
    use codec::encoder::{Encoder, EncoderStatus};
    use codec::llm::text::component::TextRequestComponent;

    let mut encoder = AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default());
    let mut wire = Vec::new();
    let mut write = |mut component: Option<&mut TextRequestComponent<&str>>| {
        let mut buffer = [0; 11];
        loop {
            match encoder.next(component.as_deref_mut(), &mut buffer).unwrap() {
                EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&buffer[..written]),
                EncoderStatus::ComponentFinished { written }
                | EncoderStatus::Finished { written } => {
                    wire.extend_from_slice(&buffer[..written]);
                    break;
                }
            }
        }
    };
    response::decode(
        AnthropicRequestDecoder::new(JsonDecoder::new()),
        REQUEST,
        1,
        |mut component| {
            write(Some(&mut component));
        },
    )
    .unwrap();
    write(None);
    encoder.finish().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&wire).unwrap(),
        expected_request()
    );
}

#[path = "support/response.rs"]
mod response;

use codec::llm::text::protocol::anthropic::response::{sse::*, text::*};

const ANTHROPIC_JSON: &[u8] = br#"{
  "type":"message","id":"msg_1","model":"claude-sonnet-4-6","role":"assistant",
  "content":[
    {"type":"thinking","thinking":"Parse the location and call the weather tool.","signature":"sig_xyz789"},
    {"type":"redacted_thinking","data":"opaque"},
    {"type":"text","text":"I'll check both days."},
    {"type":"text","text":"Let me check the weather for you.","citations":[{"type":"char_location","cited_text":"weather","document_index":0,"start_char_index":0,"end_char_index":7}]},
    {"type":"tool_use","id":"toolu_abc123","name":"get_weather","input":{"location":"Boston, MA"}},
    {"type":"tool_use","id":"toolu_def456","name":"get_forecast","input":{"location":"Boston, MA"}},
    {"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"Boston forecast"}},
    {"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","url":"https://example.com","title":"Forecast","encrypted_content":"opaque"}]}
  ],
  "stop_reason":"tool_use","stop_sequence":null,"usage":{"input_tokens":3,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":2}
}"#;

const ANTHROPIC_ERROR: &[u8] =
    br#"{"type":"error","error":{"type":"rate_limit_error","message":"busy"}}"#;

#[test]
fn json_response_round_trip() {
    response::json_roundtrip::<AnthropicTextResponseDecoder, AnthropicTextResponseEncoder>(
        ANTHROPIC_JSON,
        ANTHROPIC_ERROR,
    );
    use codec::llm::text::component::{ReasoningDetailContent, TextResponseComponent as C};
    let mut blocks = Vec::new();
    response::decode(
        AnthropicTextResponseDecoder::new(),
        ANTHROPIC_JSON,
        7,
        |component| {
            blocks.push(component.into_owned());
        },
    )
    .unwrap();
    assert!(
        blocks
            .iter()
            .any(|value| matches!(value, C::Metadata(metadata) if metadata.id == "msg_1"))
    );
    assert!(
        blocks
            .iter()
            .any(|value| matches!(value, C::TextBlock(text) if text == "I'll check both days."))
    );
    assert!(
        blocks
            .iter()
            .any(|value| matches!(value, C::AnnotatedTextBlock { .. }))
    );
    assert!(blocks.iter().any(|value| matches!(value, C::ReasoningBlock(detail) if matches!(&detail.content, ReasoningDetailContent::Text { signature: Some(value), .. } if value == "sig_xyz789"))));
    assert!(blocks.iter().any(|value| matches!(value, C::ReasoningBlock(detail) if matches!(&detail.content, ReasoningDetailContent::Encrypted { data } if data == "opaque"))));
    assert_eq!(
        blocks
            .iter()
            .filter(|value| matches!(value, C::HostedToolBlock(_)))
            .count(),
        2
    );
    assert_eq!(
        blocks
            .iter()
            .filter_map(|value| match value {
                C::ToolCall(call) => Some(call.id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        ["toolu_abc123", "toolu_def456"]
    );
    assert!(blocks.iter().any(
        |value| matches!(value, C::FinishReason { native: Some(reason), .. } if reason == "tool_use")
    ));
    assert!(
        blocks
            .iter()
            .any(|value| matches!(value, C::Usage(usage) if usage.total_tokens == 5))
    );
}
const ANTHROPIC_START: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"model\":\"demo\",\"content\":[],\"usage\":{\"input_tokens\":3}}}\n\n";

const ANTHROPIC_SSE: &str = concat!(
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Parse the location and call the weather tool."}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig_xyz789"}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Let me check the weather for you from the caf"#,
    "\u{e9}",
    r#"\n"}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"citations_delta","citation":{"type":"char_location","document_index":0,"start_char_index":0,"end_char_index":4,"cited_text":"caf\u00e9"}}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_abc123","name":"get_weather","input":{}}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"location\":\"Boston, MA\"}"}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":3,"content_block":{"type":"redacted_thinking","data":"opaque"}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":3}\n\n",
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":4,"content_block":{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{}}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":4,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":4,"delta":{"type":"input_json_delta","partial_json":"\"weather\"}"}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":4}\n\n",
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":5,"content_block":{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","url":"https://example.com"}]}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":5}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":2}}\n\n",
);

const ANTHROPIC_STOP: &str = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

const ANTHROPIC_SSE_ERROR: &str = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n";

#[test]
fn chat_stream_usage_is_opt_in_and_preserves_anthropic_cache_counts() {
    use codec::llm::text::protocol::copenai::response::sse::CompatibleOpenAISseResponseEncoder;
    use serde_json::{Value, json};

    let upstream = concat!(
        "event: message_start\n",
        r#"data: {"type":"message_start","message":{"id":"weather","type":"message","role":"assistant","content":[],"model":"demo","usage":{"input_tokens":58,"output_tokens":0,"cache_read_input_tokens":3840,"cache_creation_input_tokens":10}}}"#,
        "\n\n",
        "event: content_block_start\n",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        "\n\n",
        "event: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Sunny in Boston."}}"#,
        "\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        r#"data: {"type":"message_delta","delta":{},"usage":{"output_tokens":1}}"#,
        "\n\n",
        "event: message_delta\n",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}"#,
        "\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    for window in response::WINDOWS {
        for include_usage in [false, true] {
            let wire = response::transcode_with(
                AnthropicSseResponseDecoder::new(),
                CompatibleOpenAISseResponseEncoder::new().with_stream_usage(include_usage),
                upstream.as_bytes(),
                window,
            );
            let wire = std::str::from_utf8(&wire).unwrap();
            let events = wire.strip_suffix("data: [DONE]\n\n").unwrap();
            let chunks: Vec<Value> = events
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .map(|json| serde_json::from_str(json).unwrap())
                .collect();
            let (last, previous) = chunks.split_last().unwrap();
            if include_usage {
                assert_eq!(last["choices"], json!([]));
                assert_eq!(
                    last["usage"],
                    json!({
                        "prompt_tokens": 3908,
                        "completion_tokens": 2,
                        "total_tokens": 3910,
                        "prompt_tokens_details": {"cached_tokens": 3840, "cache_write_tokens": 10}
                    })
                );
                assert_eq!(
                    previous.last().unwrap()["choices"][0]["finish_reason"],
                    "stop"
                );
            } else {
                assert_eq!(last["choices"][0]["finish_reason"], "stop");
                assert!(last.get("usage").is_none());
            }
            assert!(previous.iter().all(|chunk| chunk.get("usage").is_none()));
        }
    }
}

#[test]
fn nonstreaming_chat_and_anthropic_translate_text_and_tools() {
    use codec::llm::text::protocol::copenai::response::text::{
        CompatibleOpenAITextResponseDecoder, CompatibleOpenAITextResponseEncoder,
    };
    use serde_json::{Value, json};

    let signed = json!({"type":"thinking","thinking":"Check Boston.","signature":"sig_weather"});
    let redacted = json!({"type":"redacted_thinking","data":"opaque"});
    let weather = json!({"type":"tool_use","id":"call_weather","name":"get_weather","input":{"city":"Boston"}});
    let forecast = json!({"type":"tool_use","id":"call_forecast","name":"get_forecast","input":{"city":"Boston"}});
    let text = "Sunny in Boston.\nBring a \"hat\".";
    for (with_tools, finish_reason, stop_reason) in [
        (false, "stop", "end_turn"),
        (true, "tool_calls", "tool_use"),
    ] {
        let mut content = vec![
            json!({"type":"text","text":"Sunny in Boston.\n"}),
            json!({"type":"text","text":"Bring a \"hat\"."}),
        ];
        if with_tools {
            content.splice(0..0, [signed.clone(), redacted.clone()]);
            content.extend([weather.clone(), forecast.clone()]);
        }
        let source = json!({
            "id":"msg_weather","type":"message","role":"assistant","model":"weather",
            "content":content,"stop_reason":stop_reason,
            "usage":{"input_tokens":9,"output_tokens":3,"cache_read_input_tokens":12}
        });
        let body = serde_json::to_vec(&source).unwrap();
        for window in response::WINDOWS {
            let chat = response::transcode_with(
                AnthropicTextResponseDecoder::new(),
                CompatibleOpenAITextResponseEncoder::new(),
                &body,
                window,
            );
            let decoded: Value = serde_json::from_slice(&chat).unwrap();
            let choice = &decoded["choices"][0];
            assert_eq!(decoded["object"], "chat.completion");
            assert_eq!(choice["index"], 0);
            assert_eq!(choice["message"]["content"], text);
            assert_eq!(choice["finish_reason"], finish_reason);
            assert_eq!(decoded["usage"]["prompt_tokens"], 21);
            assert_eq!(
                decoded["usage"]["prompt_tokens_details"]["cached_tokens"],
                12
            );
            if with_tools {
                assert_eq!(
                    choice["message"]["reasoning_details"][0]["signature"],
                    "sig_weather"
                );
                assert_eq!(
                    choice["message"]["tool_calls"][0]["function"]["arguments"],
                    r#"{"city":"Boston"}"#
                );
            }

            let translated = response::transcode_with(
                CompatibleOpenAITextResponseDecoder::new(),
                AnthropicTextResponseEncoder::new(),
                &chat,
                window,
            );
            let decoded: Value = serde_json::from_slice(&translated).unwrap();
            let content = decoded["content"].as_array().unwrap();
            assert_eq!(decoded["id"], "msg_weather");
            assert_eq!(decoded["stop_reason"], stop_reason);
            assert_eq!(decoded["usage"]["output_tokens"], 3);
            if with_tools {
                assert_eq!(
                    content,
                    &[
                        signed.clone(),
                        redacted.clone(),
                        json!({"type":"text","text":text}),
                        weather.clone(),
                        forecast.clone()
                    ]
                );
            } else {
                assert_eq!(content, &[json!({"type":"text","text":text})]);
            }
        }
    }
}

#[test]
fn sse_response_round_trip() {
    response::sse_roundtrip::<AnthropicSseResponseDecoder, AnthropicSseResponseEncoder>(
        &format!("{ANTHROPIC_START}{ANTHROPIC_SSE}"),
        ANTHROPIC_STOP,
        &format!("{ANTHROPIC_START}{ANTHROPIC_SSE_ERROR}"),
        529,
    );
}

#[test]
fn unsigned_thinking_requires_a_token_limit_stop() {
    let thinking = concat!(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Check the Boston forecast.\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    for (reason, valid) in [("max_tokens", true), ("end_turn", false)] {
        let stream = format!(
            "{ANTHROPIC_START}{thinking}event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{reason}\"}}}}\n\n{ANTHROPIC_STOP}",
        );
        assert_eq!(
            response::events::<AnthropicSseResponseDecoder>(stream.as_bytes(), 7).is_ok(),
            valid
        );
    }
}

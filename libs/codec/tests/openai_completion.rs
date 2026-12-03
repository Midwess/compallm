#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::openai_completion::request::{
    OpenAICompletionRequestDecoder, OpenAICompletionRequestEncoder,
};

const REQUEST: &[u8] = br#"{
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
        "parameters": {
          "type": "object",
          "properties": {
            "location": {
              "type": "string"
            }
          },
          "required": [
            "location"
          ]
        },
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
      "schema": {
        "type": "object",
        "properties": {
          "temp": {
            "type": "number"
          }
        },
        "required": [
          "temp"
        ]
      }
    }
  },
  "reasoning_effort": "medium",
  "stream": true,
  "stream_options": {
    "include_usage": true
  }
}"#;

#[test]
fn request_round_trip() {
    request_profile::round_trip(
        "openai_completion",
        REQUEST,
        OpenAICompletionRequestDecoder::new(JsonDecoder::new()),
        OpenAICompletionRequestEncoder::new(JsonEncoder::new(), Default::default()),
        15,
    );
}

#[test]
fn fragmented_request_matches_contiguous_request() {
    let decode = |read_size| {
        let mut components = Vec::new();
        response::decode(
            OpenAICompletionRequestDecoder::new(JsonDecoder::new()),
            REQUEST,
            read_size,
            |component| components.push(component.into_owned()),
        )
        .unwrap();
        components
    };
    assert_eq!(decode(1), decode(16 * 1024));
    #[cfg(feature = "copy-profile")]
    {
        use codec::json::copy_profile::take_copied_input_bytes;
        take_copied_input_bytes();
        decode(16 * 1024);
        assert_eq!(take_copied_input_bytes(), 0);
    }
}

#[path = "support/response.rs"]
mod response;

#[test]
fn chat_translation_keeps_text_parts_and_calls_without_reasoning_history() {
    use codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestDecoder;

    let source = br#"{"model":"gpt-5","messages":[
        {"role":"system","content":[{"type":"text","text":"Use Celsius."},{"type":"text","text":"Be brief."}]},
        {"role":"assistant","reasoning_content":"Private history"},
        {"role":"assistant","content":"I'll check.","reasoning_details":[{"type":"reasoning.encrypted","data":"opaque"}],"tool_calls":[{"id":"call_1","type":"function","function":{"name":"weather","arguments":"{}"}}]},
        {"role":"user","content":[{"type":"text","text":"What about Boston?"}]}
    ]}"#;
    let mut expected: serde_json::Value = serde_json::from_slice(source).unwrap();
    let messages = expected["messages"].as_array_mut().unwrap();
    messages.remove(1);
    messages[1]
        .as_object_mut()
        .unwrap()
        .remove("reasoning_details");
    request_profile::round_trip_with_expected(
        "compatible OpenAI to native Chat Completions",
        source,
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        OpenAICompletionRequestEncoder::new(JsonEncoder::new(), Default::default()),
        5,
        &expected,
    );
    let wire = serde_json::to_vec(&expected).unwrap();
    request_profile::round_trip(
        "native Chat Completions text parts",
        &wire,
        OpenAICompletionRequestDecoder::new(JsonDecoder::new()),
        OpenAICompletionRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
    );
    request_profile::assert_fragmented_matches(&wire, || {
        OpenAICompletionRequestDecoder::new(JsonDecoder::new())
    });
}

use codec::llm::text::protocol::openai_completion::response::{sse::*, text::*};

const CHAT_JSON: &[u8] = br#"{"object":"chat.completion","id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"message":{"role":"assistant","content":"caf\u00e9\n"},"finish_reason":"stop","logprobs":{"content":[{"token":"hello","logprob":-0.5}]},"native_finish_reason":"end_turn"},{"index":1,"message":{"role":"assistant","content":null,"refusal":"Cannot answer."},"finish_reason":"content_filter"},{"index":2,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,"prompt_tokens_details":{"cached_tokens":1},"completion_tokens_details":{"reasoning_tokens":1},"is_byok":false,"cost":0.001,"cost_details":{"upstream_inference_cost":0.001}},"provider":"example","system_fingerprint":"fp_1","service_tier":"default"}"#;

const CHAT_ERROR: &[u8] = br#"{"error":{"code":429,"message":"busy"}}"#;

#[test]
fn json_response_round_trip() {
    response::json_roundtrip::<
        OpenAICompletionTextResponseDecoder,
        OpenAICompletionTextResponseEncoder,
    >(CHAT_JSON, CHAT_ERROR);
}
const CHAT_SSE: &str = concat!(
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","content":"caf"#,
    "\u{e9}",
    r#"\n"}}]}"#,
    "\n\n",
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
    "\n\n",
    r#"data: {"id":"chat_1","created":1,"model":"demo","provider":"example","system_fingerprint":"fp_1","service_tier":"default","choices":[{"index":1,"delta":{"role":"assistant","refusal":"Cannot answer."},"finish_reason":"content_filter","native_finish_reason":"refusal","logprobs":{"refusal":[]}}]}"#,
    "\n\n",
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[{"index":2,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#,
    "\n\n",
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5,"prompt_tokens_details":{"cached_tokens":1},"completion_tokens_details":{"reasoning_tokens":1},"is_byok":false,"cost":0.001,"cost_details":{"upstream_inference_cost":0.001}}}"#,
    "\n\n",
);

const CHAT_STOP: &str = "data: [DONE]\n\n";

const CHAT_SSE_ERROR: &str = "data: {\"id\":\"chat_1\",\"created\":1,\"model\":\"demo\",\"choices\":[],\"error\":{\"code\":429,\"message\":\"busy\"}}\n\n";

#[test]
fn sse_response_round_trip() {
    response::sse_roundtrip::<OpenAICompletionSseResponseDecoder, OpenAICompletionSseResponseEncoder>(
        CHAT_SSE,
        CHAT_STOP,
        CHAT_SSE_ERROR,
        429,
    );
}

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
        14,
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

use codec::llm::text::protocol::openai_completion::response::{sse::*, text::*};

const CHAT_JSON: &[u8] = br#"{"object":"chat.completion","id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"message":{"role":"assistant","content":"caf\u00e9\n"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;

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
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#,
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

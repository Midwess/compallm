#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::copenai::request::{
    CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestEncoder,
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
    request_profile::round_trip_with_expected(
        "copenai",
        &wire,
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        CompatibleOpenAIRequestEncoder::new(JsonEncoder::new(), Default::default()),
        17,
        &request,
    );
    request_profile::assert_fragmented_matches(&wire, || {
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new())
    });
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

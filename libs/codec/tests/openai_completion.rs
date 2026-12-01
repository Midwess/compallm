#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::openai_completion::request::{
    OpenAICompletionRequestDecoder, OpenAICompletionRequestEncoder,
};

#[test]
fn request_round_trip() {
    let body = br#"{"model":"model","messages":[{"role":"system","content":"Answer briefly."},{"role":"user","content":"Say hello."},{"role":"assistant","content":"Hello!"}]}"#;
    request_profile::round_trip(
        "openai_completion",
        body,
        OpenAICompletionRequestDecoder::new(JsonDecoder::new()),
        OpenAICompletionRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
    );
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

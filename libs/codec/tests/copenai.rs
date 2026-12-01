#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::copenai::request::{
    CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestEncoder,
};

#[test]
fn request_round_trip() {
    let body = br#"{"model":"model","messages":[{"role":"system","content":"Answer briefly."},{"role":"user","content":"Say hello."},{"role":"assistant","content":"Hello!"}]}"#;
    request_profile::round_trip(
        "copenai",
        body,
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        CompatibleOpenAIRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
    );
}

#[path = "support/response.rs"]
mod response;

use codec::llm::text::protocol::copenai::response::{sse::*, text::*};

const COMPAT_JSON: &[u8] = br#"{"object":"chat.completion","id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"message":{"role":"assistant","content":"caf\u00e9\n","reasoning_details":[{"type":"reasoning.summary","summary":"brief"}]},"finish_reason":"stop"},{"index":1,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;

const CHAT_ERROR: &[u8] = br#"{"error":{"code":429,"message":"busy"}}"#;

#[test]
fn json_response_round_trip() {
    response::json_roundtrip::<
        CompatibleOpenAITextResponseDecoder,
        CompatibleOpenAITextResponseEncoder,
    >(COMPAT_JSON, CHAT_ERROR);
}
const COMPAT_SSE: &str = concat!(
    r#"data: {"id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":"}}],"reasoning_details":[{"type":"reasoning.summary","summary":"brief"}]}}]}"#,
    "\n\n",
    r#"data: {"id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#,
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
}

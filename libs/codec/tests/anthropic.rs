#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::anthropic::request::{
    AnthropicRequestDecoder, AnthropicRequestEncoder,
};

#[test]
fn request_round_trip() {
    let body = br#"{"model":"model","system":"Answer briefly.","messages":[{"role":"user","content":"Say hello."},{"role":"assistant","content":"Hello!"}],"max_tokens":1024}"#;
    request_profile::round_trip(
        "anthropic",
        body,
        AnthropicRequestDecoder::new(JsonDecoder::new()),
        AnthropicRequestEncoder::new(JsonEncoder::new(), Default::default()),
        5,
    );
}

#[path = "support/response.rs"]
mod response;

use codec::llm::text::protocol::anthropic::response::{sse::*, text::*};

const ANTHROPIC_JSON: &[u8] = br#"{"type":"message","id":"msg_1","model":"demo","role":"assistant","content":[{"type":"thinking","thinking":"brief","signature":"sig"},{"type":"redacted_thinking","data":"opaque"},{"type":"text","text":"source","citations":[{"type":"char_location","cited_text":"source","document_index":0,"start_char_index":0,"end_char_index":6}]},{"type":"tool_use","id":"toolu_1","name":"lookup","input":{"q":1}}],"stop_reason":"tool_use","stop_sequence":null,"usage":{"input_tokens":3,"output_tokens":2}}"#;

const ANTHROPIC_ERROR: &[u8] =
    br#"{"type":"error","error":{"type":"rate_limit_error","message":"busy"}}"#;

#[test]
fn json_response_round_trip() {
    response::json_roundtrip::<AnthropicTextResponseDecoder, AnthropicTextResponseEncoder>(
        ANTHROPIC_JSON,
        ANTHROPIC_ERROR,
    );
}
const ANTHROPIC_START: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"model\":\"demo\",\"content\":[],\"usage\":{\"input_tokens\":3}}}\n\n";

const ANTHROPIC_SSE: &str = concat!(
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"caf"#,
    "\u{e9}",
    r#"\n"}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"citations_delta","citation":{"type":"char_location","document_index":0,"start_char_index":0,"end_char_index":4,"cited_text":"caf\u00e9"}}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
);

const ANTHROPIC_STOP: &str = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

const ANTHROPIC_SSE_ERROR: &str = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n";

#[test]
fn sse_response_round_trip() {
    response::sse_roundtrip::<AnthropicSseResponseDecoder, AnthropicSseResponseEncoder>(
        &format!("{ANTHROPIC_START}{ANTHROPIC_SSE}"),
        ANTHROPIC_STOP,
        &format!("{ANTHROPIC_START}{ANTHROPIC_SSE_ERROR}"),
        529,
    );
}

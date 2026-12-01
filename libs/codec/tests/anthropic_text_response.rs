#[path = "support/allocation.rs"]
mod allocation;

use allocation::AllocationMeasurement;
use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderStatus};
use codec::llm::text::component::TextResponseComponent as C;
use codec::llm::text::protocol::anthropic::response::text::{
    AnthropicTextResponseDecoder, AnthropicTextResponseEncoder,
};

#[test]
fn roundtrips_fragmented_text_blocks_and_usage() {
    let body = br#"{"content":[{"type":"text","text":"hello\n","citations":[]},{"type":"text","text":"world"}],"stop_reason":"end_turn","usage":{"input_tokens":4,"output_tokens":3,"cache_read_input_tokens":2},"id":"msg_1","model":"claude","type":"message","role":"assistant"}"#;
    let mut decoder = AnthropicTextResponseDecoder::new();
    let mut encoder = AnthropicTextResponseEncoder::new();
    let mut wire = Vec::new();
    let mut output = [0];
    let mut usage_before_eof = false;
    let mut blocks = 0;
    for mut input in body.chunks(1) {
        loop {
            let measurement = AllocationMeasurement::start();
            let status = decoder.next(&mut input, false).unwrap();
            let count = measurement.snapshot();
            drop(measurement);
            assert_eq!(
                count.allocations + count.reallocations + count.requested_bytes,
                0
            );
            let DecoderStatus::Component(mut component) = status else {
                break;
            };
            match &component {
                C::TextBlock(text) => {
                    assert_eq!(*text, ["hello\n", "world"][blocks]);
                    blocks += 1;
                }
                C::Choice(_) => panic!("text blocks must not be assembled"),
                C::Usage(_) => usage_before_eof = true,
                _ => {}
            }
            loop {
                match encoder.next(Some(&mut component), &mut output).unwrap() {
                    EncoderStatus::NeedOutput { written } => {
                        wire.extend_from_slice(&output[..written])
                    }
                    EncoderStatus::ComponentFinished { written } => {
                        wire.extend_from_slice(&output[..written]);
                        break;
                    }
                    EncoderStatus::Finished { .. } => panic!(),
                }
            }
        }
    }
    assert!(usage_before_eof);
    assert_eq!(blocks, 2);
    assert!(matches!(
        decoder.next(&mut &[][..], true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();
    loop {
        match <_ as Encoder<C<&str>>>::next(&mut encoder, None, &mut output).unwrap() {
            EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
            EncoderStatus::Finished { written } => {
                wire.extend_from_slice(&output[..written]);
                break;
            }
            EncoderStatus::ComponentFinished { .. } => panic!(),
        }
    }
    <_ as Encoder<C<&str>>>::finish(encoder).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(value["id"], "msg_1");
    assert_eq!(value["content"][0]["text"], "hello\n");
    assert_eq!(value["content"][1]["text"], "world");
    assert_eq!(value["stop_reason"], "end_turn");
    assert_eq!(value["usage"]["input_tokens"], 6);
}

#[test]
fn roundtrips_errors_and_rejects_unsupported_blocks() {
    let body = br#"{"type":"error","error":{"type":"rate_limit_error","message":"busy"}}"#;
    let mut decoder = AnthropicTextResponseDecoder::new();
    let mut input = body.as_slice();
    let DecoderStatus::Component(mut component) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert!(matches!(&component, C::Error(error) if error.code == 429));
    let mut encoder = AnthropicTextResponseEncoder::new();
    let mut output = [0; 256];
    let EncoderStatus::ComponentFinished { written } =
        encoder.next(Some(&mut component), &mut output).unwrap()
    else {
        panic!()
    };
    let EncoderStatus::Finished { written: end } =
        <_ as Encoder<C<&str>>>::next(&mut encoder, None, &mut output[written..]).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output[..written + end]).unwrap(),
        serde_json::from_slice::<serde_json::Value>(body).unwrap()
    );
    <_ as Encoder<C<&str>>>::finish(encoder).unwrap();
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();

    for body in [
        br#"{"type":"message","role":"assistant","id":"msg_1","model":"claude","content":[{"type":"tool_use"}]}"#.as_slice(),
        br#"{"type":"error","error":{"type":"rate_limit_error","message":"busy"}} {}"#.as_slice(),
    ] {
        let mut decoder = AnthropicTextResponseDecoder::new();
        let mut input = body;
        loop {
            match decoder.next(&mut input, true) {
                Ok(DecoderStatus::Component(_)) => {}
                Err(_) => break,
                _ => panic!("invalid response accepted"),
            }
        }
    }
}

#[test]
fn roundtrips_borrowed_citations_thinking_and_tool_blocks() {
    let body = br#"{"type":"message","role":"assistant","id":"msg_1","model":"demo","content":[{"type":"thinking","thinking":"example","signature":"sig"},{"type":"redacted_thinking","data":"opaque"},{"type":"text","text":"source","citations":[{"type":"char_location","cited_text":"source","document_index":0,"start_char_index":0,"end_char_index":6}]},{"type":"tool_use","id":"toolu_1","name":"lookup","input":{"x":1}}],"stop_reason":"tool_use","stop_sequence":null}"#;
    let mut decoder = AnthropicTextResponseDecoder::new();
    let mut encoder = AnthropicTextResponseEncoder::new();
    let mut output = [0; 512];
    let mut written = 0;
    let mut input = body.as_slice();
    while let DecoderStatus::Component(mut component) = decoder.next(&mut input, true).unwrap() {
        if let C::ToolCall(call) = &component {
            let raw = call.function.arguments.as_ref();
            assert_eq!(raw, "{\"x\":1}");
            let offset = body
                .windows(raw.len())
                .position(|bytes| bytes == raw.as_bytes())
                .unwrap();
            assert_eq!(raw.as_ptr(), body[offset..].as_ptr());
        }
        if let C::AnnotatedTextBlock { citations, .. } = &component {
            let raw = citations.as_ref();
            let offset = body
                .windows(raw.len())
                .position(|bytes| bytes == raw.as_bytes())
                .unwrap();
            assert_eq!(raw.as_ptr(), body[offset..].as_ptr());
        }
        let EncoderStatus::ComponentFinished { written: count } = encoder
            .next(Some(&mut component), &mut output[written..])
            .unwrap()
        else {
            panic!()
        };
        written += count;
    }
    decoder.finish().unwrap();
    let EncoderStatus::Finished { written: count } =
        <_ as Encoder<C<&str>>>::next(&mut encoder, None, &mut output[written..]).unwrap()
    else {
        panic!()
    };
    <_ as Encoder<C<&str>>>::finish(encoder).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output[..written + count]).unwrap(),
        serde_json::from_slice::<serde_json::Value>(body).unwrap()
    );
}

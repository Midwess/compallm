use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderStatus};
use codec::llm::text::component::{Content, TextResponseComponent as C};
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
    for mut input in body.chunks(1) {
        while let DecoderStatus::Component(mut component) = decoder.next(&mut input, false).unwrap()
        {
            match &component {
                C::Choice(choice) => assert!(
                    matches!(&choice.output.message.content, Some(Content::Array(parts)) if parts.len() == 2)
                ),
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

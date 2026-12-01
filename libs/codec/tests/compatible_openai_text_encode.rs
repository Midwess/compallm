use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderError, EncoderStatus};
use codec::llm::text::component::TextResponseComponent;
use codec::llm::text::protocol::copenai::response::text::{
    CompatibleOpenAITextResponseDecoder, CompatibleOpenAITextResponseEncoder,
};

#[test]
fn roundtrips_borrowed_response_with_partial_output() {
    let mut input = br#"{
        "id":"gen-1","created":1,"model":"demo","provider":"test",
        "usage":{"prompt_tokens":4,"completion_tokens":2,"total_tokens":6},
        "choices":[
            {"index":0,"message":{"role":"assistant","content":"hello\nworld","refusal":"no"},"finish_reason":"stop"},
            {"index":1,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function","function":{"name":"lookup","arguments":"{\"x\":1}"}}],"reasoning_details":[{"type":"reasoning.summary","summary":"brief"}]},"finish_reason":"tool_calls"}
        ]
    }"#.as_slice();
    let expected: serde_json::Value = serde_json::from_slice(input).unwrap();
    let mut decoder = CompatibleOpenAITextResponseDecoder::new();
    let mut encoder = CompatibleOpenAITextResponseEncoder::new();
    let mut wire = Vec::new();
    while let DecoderStatus::Component(mut component) = decoder.next(&mut input, true).unwrap() {
        let mut output = [0];
        loop {
            match encoder.next(Some(&mut component), &mut output).unwrap() {
                EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
                EncoderStatus::ComponentFinished { written } => {
                    wire.extend_from_slice(&output[..written]);
                    break;
                }
                EncoderStatus::Finished { .. } => panic!(),
            }
        }
    }
    decoder.finish().unwrap();
    assert_eq!(
        <_ as Encoder<BorrowedComponent<'_>>>::next(&mut encoder, None, &mut []).unwrap(),
        EncoderStatus::NeedOutput { written: 0 }
    );
    finish(encoder, &mut wire);
    let actual: serde_json::Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(actual["object"], "chat.completion");
    assert_eq!(actual["choices"], expected["choices"]);
    assert_eq!(actual["usage"], expected["usage"]);
    assert_eq!(actual["provider"], "test");
}

#[test]
fn encodes_error_only_and_empty_choices() {
    for body in [
        br#"{"error":{"code":429,"message":"rate limited"}}"#.as_slice(),
        br#"{"object":"chat.completion","id":"gen-1","created":1,"model":"demo","choices":[]}"#
            .as_slice(),
    ] {
        let mut decoder = CompatibleOpenAITextResponseDecoder::new();
        let mut encoder = CompatibleOpenAITextResponseEncoder::new();
        let mut input = body;
        let mut output = [0; 512];
        let mut wire = Vec::new();
        assert_eq!(
            <_ as Encoder<BorrowedComponent<'_>>>::next(&mut encoder, None, &mut output),
            Err(EncoderError::IncompleteInput)
        );
        let DecoderStatus::Component(mut component) = decoder.next(&mut input, true).unwrap()
        else {
            panic!()
        };
        let EncoderStatus::ComponentFinished { written } =
            encoder.next(Some(&mut component), &mut output).unwrap()
        else {
            panic!()
        };
        wire.extend_from_slice(&output[..written]);
        assert!(matches!(
            decoder.next(&mut input, true),
            Ok(DecoderStatus::Finished)
        ));
        finish(encoder, &mut wire);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&wire).unwrap(),
            serde_json::from_slice::<serde_json::Value>(body).unwrap()
        );
    }
}

type BorrowedComponent<'a> = TextResponseComponent<&'a str>;

fn finish(mut encoder: CompatibleOpenAITextResponseEncoder, wire: &mut Vec<u8>) {
    let mut output = [0];
    loop {
        match <_ as Encoder<BorrowedComponent<'_>>>::next(&mut encoder, None, &mut output).unwrap()
        {
            EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
            EncoderStatus::Finished { written } => {
                wire.extend_from_slice(&output[..written]);
                break;
            }
            EncoderStatus::ComponentFinished { .. } => panic!(),
        }
    }
    <_ as Encoder<BorrowedComponent<'_>>>::finish(encoder).unwrap();
}

use codec::decoder::{Decoder, DecoderStatus};
use codec::llm::text::component::{Collection, Content, Role, TextResponseComponent as C};
use codec::llm::text::protocol::copenai::response::text::CompatibleOpenAITextResponseDecoder;

#[test]
fn streams_completed_choices_with_late_metadata() {
    let body = br#"{
        "choices":[
            {"index":0,"message":{"role":"assistant","content":"h\u00e9"},"finish_reason":"stop"},
            {"index":1,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"x\":1}"}}],"reasoning_details":[{"type":"reasoning.summary","summary":"brief"}]},"finish_reason":"tool_calls","native_finish_reason":"tool_use"}
        ],
        "ignored":{"items":[{"choices":false}]},
        "usage":{"prompt_tokens":4,"completion_tokens":2,"total_tokens":6,"cost":0.01},
        "object":"chat.completion","id":"gen-1","created":1,"model":"demo","provider":"test"
    }"#;
    for size in [1, 16, body.len()] {
        let mut decoder = CompatibleOpenAITextResponseDecoder::new();
        let mut output = Vec::new();
        for chunk in body.chunks(size) {
            let mut input = chunk;
            loop {
                match decoder.next(&mut input, false).unwrap() {
                    DecoderStatus::Component(value) => output.push(value.into_owned()),
                    DecoderStatus::NeedInput => break,
                    DecoderStatus::Finished => panic!(),
                }
            }
            assert!(input.is_empty());
        }
        assert!(matches!(
            decoder.next(&mut &[][..], true),
            Ok(DecoderStatus::Finished)
        ));
        decoder.finish().unwrap();

        let [
            C::Choice(first),
            C::Choice(second),
            C::Usage(usage),
            C::Metadata(metadata),
        ] = output.as_slice()
        else {
            panic!()
        };
        assert_eq!(first.output.message.role, Role::Assistant);
        assert_eq!(
            first.output.message.content,
            Some(Content::Text("h\u{e9}".into()))
        );
        assert_eq!(second.index, 1);
        assert_eq!(second.output.message.content, Some(Content::Null));
        let Some(Collection::Single(call)) = &second.output.message.tool_calls else {
            panic!()
        };
        assert_eq!(call.function.name, "lookup");
        assert_eq!(second.native_finish_reason.as_deref(), Some("tool_use"));
        assert_eq!(usage.total_tokens, 6);
        assert_eq!(metadata.provider.as_deref(), Some("test"));
    }
}

#[test]
fn decodes_provider_errors_and_rejects_truncated_or_trailing_json() {
    let mut decoder = CompatibleOpenAITextResponseDecoder::new();
    let mut input = br#"{"error":{"code":429,"message":"rate limited"}}"#.as_slice();
    let Ok(DecoderStatus::Component(C::Error(error))) = decoder.next(&mut input, true) else {
        panic!()
    };
    assert_eq!(error.code, 429);
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();

    for body in [
        br#"{"error":{"code":429,"message":"rate limited"}"#.as_slice(),
        br#"{"error":{"code":429,"message":"rate limited"}} {}"#.as_slice(),
    ] {
        let mut decoder = CompatibleOpenAITextResponseDecoder::new();
        let mut input = body;
        assert!(matches!(
            decoder.next(&mut input, true),
            Ok(DecoderStatus::Component(C::Error(_)))
        ));
        assert!(decoder.next(&mut input, true).is_err());
        assert!(decoder.finish().is_err());
    }
}

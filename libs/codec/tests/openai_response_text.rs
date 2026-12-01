use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderStatus};
use codec::llm::text::component::{Content, TextResponseComponent};
use codec::llm::text::protocol::openai_response::response::text::{
    OpenAIResponseTextDecoder, OpenAIResponseTextEncoder,
};

#[test]
fn decodes_completed_items_before_eof() {
    let body = br#"{"output":[{"type":"message","id":"msg_1","role":"assistant","status":"completed","content":[{"type":"output_text","text":"hello\n","annotations":[]}]},{"type":"message","id":"msg_2","role":"assistant","content":[{"type":"refusal","refusal":"no"}]}],"usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5,"input_tokens_details":{"cached_tokens":1}},"id":"resp_1","object":"response","created_at":100,"status":"completed","model":"demo"}"#;
    for size in [1, 16, body.len()] {
        let mut decoder = OpenAIResponseTextDecoder::new();
        let mut values = Vec::new();
        for mut input in body.chunks(size) {
            while let DecoderStatus::Component(value) = decoder.next(&mut input, false).unwrap() {
                values.push(value.into_owned());
            }
            assert!(input.is_empty());
        }
        use TextResponseComponent as C;
        let [
            C::Choice(text),
            C::Choice(refusal),
            C::Usage(usage),
            C::Metadata(metadata),
        ] = values.as_slice()
        else {
            panic!()
        };
        assert_eq!(
            text.output.message.content,
            Some(Content::Text("hello\n".into()))
        );
        assert_eq!(refusal.index, 1);
        assert_eq!(refusal.output.refusal.as_deref(), Some("no"));
        assert_eq!(usage.total_tokens, 5);
        assert_eq!(metadata.created, Some(100));
        assert!(matches!(
            decoder.next(&mut &[][..], true),
            Ok(DecoderStatus::Finished)
        ));
        decoder.finish().unwrap();
    }
}

#[test]
fn decodes_error_metadata_and_rejects_unsupported_items() {
    let mut decoder = OpenAIResponseTextDecoder::new();
    let mut input = br#"{"object":"response","output":[],"status":"failed","error":{"code":"server_error","message":"busy"}}"#.as_slice();
    let DecoderStatus::Component(TextResponseComponent::Error(error)) =
        decoder.next(&mut input, true).unwrap()
    else {
        panic!()
    };
    assert_eq!(error.message, "busy");
    assert!(error.metadata.unwrap().as_str().contains("server_error"));
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();

    let mut decoder = OpenAIResponseTextDecoder::new();
    let mut input =
        br#"{"object":"response","output":[{"type":"web_search_call","id":"tool_1"}]}"#.as_slice();
    assert!(decoder.next(&mut input, true).is_err());
}

#[test]
fn roundtrips_output_item_ids_and_errors_with_one_byte_output() {
    for body in [
        br#"{"object":"response","status":"completed","output":[{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"hello\n","annotations":[{"type":"file_citation","file_id":"file_1","filename":"example.txt","index":0}]}]},{"type":"message","id":"msg_2","role":"assistant","content":[{"type":"refusal","refusal":"no"}]}],"id":"resp_1","created_at":1,"model":"demo","usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}}"#.as_slice(),
        br#"{"error":{"code":"model_not_found","message":"unavailable"}}"#.as_slice(),
        br#"{"object":"response","status":"incomplete","incomplete_details":{"reason":"future_reason"},"output":[{"type":"message","id":"msg_1","role":"assistant","status":"incomplete","content":[{"type":"output_text","text":"partial","annotations":[],"logprobs":[{"token":"partial","logprob":-0.5}]}]}],"id":"resp_1","created_at":1,"model":"demo"}"#.as_slice(),
        br#"{"object":"response","status":"completed","output":[{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"brief"}],"encrypted_content":"opaque"},{"type":"function_call","id":"fc_1","call_id":"call_1","name":"lookup","arguments":"{\"x\":1}","status":"completed"}],"id":"resp_1","created_at":1,"model":"demo"}"#.as_slice(),
    ] {
        let mut decoder = OpenAIResponseTextDecoder::new();
        let mut encoder = OpenAIResponseTextEncoder::new();
        let mut input = body;
        let mut output = [0];
        let mut wire = Vec::new();
        while let DecoderStatus::Component(mut component) = decoder.next(&mut input, true).unwrap() {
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
        loop {
            match <_ as Encoder<TextResponseComponent<&str>>>::next(&mut encoder, None, &mut output).unwrap() {
                EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
                EncoderStatus::Finished { written } => {
                    wire.extend_from_slice(&output[..written]);
                    break;
                }
                EncoderStatus::ComponentFinished { .. } => panic!(),
            }
        }
        <_ as Encoder<TextResponseComponent<&str>>>::finish(encoder).unwrap();
        let actual: serde_json::Value = serde_json::from_slice(&wire).unwrap();
        if actual.get("error").is_some() {
            assert_eq!(actual["error"]["code"], "model_not_found");
            assert_eq!(actual["error"]["message"], "unavailable");
        } else if actual["output"][0]["type"] == "reasoning" || actual["status"] == "incomplete" {
            let expected: serde_json::Value = serde_json::from_slice(body).unwrap();
            assert_eq!(actual, expected);
        } else {
            assert_eq!(actual["output"][0]["id"], "msg_1");
            assert_eq!(actual["output"][1]["id"], "msg_2");
            assert_eq!(actual["output"][0]["content"][0]["text"], "hello\n");
            assert_eq!(actual["output"][0]["content"][0]["annotations"][0]["file_id"], "file_1");
            assert_eq!(actual["output"][1]["content"][0]["refusal"], "no");
            assert_eq!(actual["usage"]["total_tokens"], 5);
        }
    }
}

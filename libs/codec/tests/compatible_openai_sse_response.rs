use codec::decoder::{Decoder, DecoderStatus};
use codec::llm::text::component::{Collection, Content};
use codec::llm::text::protocol::copenai::response::sse::{
    CompatibleOpenAISseResponseDecoder, SseResponseDecodeError,
};

#[test]
fn decodes_fragmented_sse_with_tools_and_final_usage() {
    let stream = concat!(
        "\u{feff}: OPENROUTER PROCESSING\r\n\r\n",
        "data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\r\n",
        "data: \"choices\":[{\"index\":0,\"delta\":{\"content\":\"h\\u00e9\",\"tool_calls\":[{\"index\":1,\"function\":{\"arguments\":\"{\\\"x\"}}],\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"think\"}]}}]}\r\n\r\n",
        "data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\",\"native_finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2,\"total_tokens\":6}}\n\n",
        "data: [DONE]\r\r",
    );
    for size in [1, 16, stream.len()] {
        let mut decoder = CompatibleOpenAISseResponseDecoder::new();
        let mut components = Vec::new();
        let mut finished = false;
        for chunk in stream.as_bytes().chunks(size) {
            let mut input = chunk;
            loop {
                match decoder.next(&mut input, false).unwrap() {
                    DecoderStatus::Component(chunk) => components.push(chunk.into_owned()),
                    DecoderStatus::NeedInput => break,
                    DecoderStatus::Finished => {
                        finished = true;
                        break;
                    }
                }
            }
        }
        assert!(finished);
        decoder.finish().unwrap();
        let [first, usage] = components.as_slice() else {
            panic!()
        };
        let Some(Collection::Single(choice)) = first.choices() else {
            panic!()
        };
        assert_eq!(choice.output.content, Some(Content::Text("h\u{e9}".into())));
        let Some(Collection::Single(tool)) = &choice.output.tool_calls else {
            panic!()
        };
        assert_eq!(tool.index, 1);
        assert_eq!(tool.arguments.as_deref(), Some("{\"x"));
        assert_eq!(usage.usage().unwrap().total_tokens, 6);
        let Some(Collection::Single(choice)) = usage.choices() else {
            panic!()
        };
        assert_eq!(choice.finish_reason.as_deref(), Some("stop"));
    }
}

#[test]
fn borrows_contiguous_payload_and_distinguishes_error_from_truncation() {
    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let stream = b"data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\"choices\":[],\"error\":{\"code\":502,\"message\":\"disconnected\"}}\n\n";
    let mut input = stream.as_slice();
    let DecoderStatus::Component(chunk) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert_eq!(chunk.error().unwrap().code, 502);
    assert_eq!(chunk.metadata().id.as_ptr(), stream[13..].as_ptr());
    assert!(chunk.choices().is_none_or(Collection::is_empty));
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();

    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut input = b"data: [DONE]\n".as_slice();
    assert!(matches!(
        decoder.next(&mut input, true),
        Err(SseResponseDecodeError::IncompleteStream)
    ));

    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut input =
        b"data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\"choices\":[]} {}\n\n"
            .as_slice();
    assert!(matches!(
        decoder.next(&mut input, true),
        Err(SseResponseDecodeError::Json(_))
    ));
}
#[test]
fn fragmented_chat_chunk_skips_large_unused_field_and_waits_for_event_end() {
    let ignored = "0,".repeat(525_000);
    let wire = format!(
        "data: {{\"ignored\":[{ignored}0],\"id\":\"gen-1\",\"created\":1,\"model\":\"demo\",\n\
        data: \"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"hello\"}}}}]}}\n"
    );
    assert!(wire.len() > 1024 * 1024);
    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut initial =
        b"data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"demo\",\"choices\":[]}\n\n".as_slice();
    assert!(matches!(
        decoder.next(&mut initial, false),
        Ok(DecoderStatus::Component(_))
    ));
    for mut input in wire.as_bytes().chunks(16_384) {
        assert!(matches!(
            decoder.next(&mut input, false),
            Ok(DecoderStatus::NeedInput)
        ));
    }
    let mut boundary = b"\n".as_slice();
    let DecoderStatus::Component(chunk) = decoder.next(&mut boundary, false).unwrap() else {
        panic!("expected delta")
    };
    let Some(Collection::Single(choice)) = chunk.choices() else {
        panic!("expected one choice")
    };
    assert_eq!(choice.output.content, Some(Content::Text("hello")));
    for mut input in b"data: [DONE]\n\n".chunks(1) {
        let status = decoder.next(&mut input, false).unwrap();
        assert!(matches!(
            status,
            DecoderStatus::NeedInput | DecoderStatus::Finished
        ));
    }
    decoder.finish().unwrap();
}

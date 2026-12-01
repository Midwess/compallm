use codec::decoder::{Decoder, DecoderStatus};
use codec::llm::text::component::{Collection, Content};
use codec::llm::text::protocol::anthropic::response::sse::{
    AnthropicSseResponseDecodeError, AnthropicSseResponseDecoder,
};

const START: &str = concat!(
    "event: message_start\r\n",
    "data: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[],\"usage\":{\"input_tokens\":4,\"cache_read_input_tokens\":3,\"output_tokens\":1}}}\r\n\r\n",
);

#[test]
fn accepts_large_fragmented_data_lines_without_buffering_an_event() {
    let mut decoder = AnthropicSseResponseDecoder::new();
    assert!(matches!(
        decoder.next(&mut START.as_bytes(), false),
        Ok(DecoderStatus::Component(_))
    ));
    let mut start = b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n".as_slice();
    assert!(matches!(
        decoder.next(&mut start, false),
        Ok(DecoderStatus::NeedInput)
    ));
    let mut prefix = b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"text\":\"hello\",\"ignored\":[".as_slice();
    assert!(matches!(
        decoder.next(&mut prefix, false),
        Ok(DecoderStatus::NeedInput)
    ));
    let spaces = [b' '; 16_384];
    for _ in 0..513 {
        assert!(matches!(
            decoder.next(&mut spaces.as_slice(), false),
            Ok(DecoderStatus::NeedInput)
        ));
    }
    let mut suffix = b"0],\"type\":\"text_delta\"}}\n\n".as_slice();
    let DecoderStatus::Component(chunk) = decoder.next(&mut suffix, false).unwrap() else {
        panic!()
    };
    assert!(
        matches!(chunk.choices(), Some(Collection::Single(choice)) if choice.output.content == Some(Content::Text("hello")))
    );
}

#[test]
fn decodes_fragmented_text_and_cumulative_usage() {
    let stream = format!(
        "{START}{}",
        concat!(
            "event: ping\ndata: {\"type\":\"ping\"}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\\n\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        )
    );
    for size in [1, 16, 16384] {
        let mut decoder = AnthropicSseResponseDecoder::new();
        let mut chunks = Vec::new();
        for mut input in stream.as_bytes().chunks(size) {
            while let DecoderStatus::Component(chunk) = decoder.next(&mut input, false).unwrap() {
                chunks.push(chunk.into_owned());
            }
        }
        assert!(matches!(
            decoder.next(&mut &[][..], true),
            Ok(DecoderStatus::Finished)
        ));
        decoder.finish().unwrap();
        let [start, text, stop] = chunks.as_slice() else {
            panic!()
        };
        assert_eq!(start.metadata().id, "msg_1");
        assert_eq!(start.metadata().created, None);
        let Some(Collection::Single(choice)) = text.choices() else {
            panic!()
        };
        assert_eq!(choice.output.content, Some(Content::Text("hi\n".into())));
        let Some(Collection::Single(choice)) = stop.choices() else {
            panic!()
        };
        assert_eq!(choice.finish_reason.as_deref(), Some("stop"));
        assert_eq!(choice.native_finish_reason.as_deref(), Some("end_turn"));
        assert_eq!(stop.usage().unwrap().total_tokens, 12);
    }
}

#[test]
fn distinguishes_terminal_error_from_incomplete_and_unsupported_streams() {
    let mut decoder = AnthropicSseResponseDecoder::new();
    let mut input = START.as_bytes();
    assert!(matches!(
        decoder.next(&mut input, false),
        Ok(DecoderStatus::Component(_))
    ));
    let mut input = b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n".as_slice();
    let DecoderStatus::Component(chunk) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert_eq!(chunk.error().unwrap().code, 529);
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();

    let mut decoder = AnthropicSseResponseDecoder::new();
    let mut input = START.as_bytes();
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Component(_))
    ));
    assert!(matches!(
        decoder.next(&mut input, true),
        Err(AnthropicSseResponseDecodeError::IncompleteStream)
    ));

    let mut decoder = AnthropicSseResponseDecoder::new();
    let mut input = START.as_bytes();
    assert!(matches!(
        decoder.next(&mut input, false),
        Ok(DecoderStatus::Component(_))
    ));
    let mut input = b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\"}}\n\n".as_slice();
    assert!(matches!(
        decoder.next(&mut input, true),
        Err(AnthropicSseResponseDecodeError::UnsupportedContent)
    ));
}

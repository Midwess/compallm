use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderStatus};
use codec::llm::text::component::{Collection, Content, SSETextResponseComponent};

#[test]
fn roundtrips_tool_fragments_without_assembling_input() {
    roundtrip_chunks(concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"model\":\"demo\",\"content\":[]}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"lookup\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"x\\\":\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"1}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ).as_bytes());
}

#[test]
fn roundtrips_signed_and_redacted_thinking_events() {
    roundtrip_chunks(concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"model\":\"demo\",\"content\":[]}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"example\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"opaque\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ).as_bytes());
}

#[test]
fn roundtrips_citation_deltas_on_distinct_text_blocks() {
    roundtrip_chunks(concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"model\":\"demo\",\"content\":[]}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"first\",\"citations\":[]}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"second\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"citations_delta\",\"citation\":{\"type\":\"char_location\",\"cited_text\":\"second\",\"document_index\":0,\"start_char_index\":0,\"end_char_index\":6}}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ).as_bytes());
}

fn roundtrip_chunks(mut input: &[u8]) {
    let mut decoder = AnthropicSseResponseDecoder::new();
    let mut encoder = AnthropicSseResponseEncoder::new();
    let mut wire = Vec::new();
    let mut chunks = Vec::new();
    while let DecoderStatus::Component(mut chunk) = decoder.next(&mut input, true).unwrap() {
        chunks.push(chunk.clone().into_owned());
        write(&mut encoder, Some(&mut chunk), &mut wire);
    }
    decoder.finish().unwrap();
    write(&mut encoder, None, &mut wire);
    <_ as Encoder<SSETextResponseComponent<&str>>>::finish(encoder).unwrap();
    let mut decoder = AnthropicSseResponseDecoder::new();
    let mut input = wire.as_slice();
    for expected in chunks {
        let DecoderStatus::Component(chunk) = decoder.next(&mut input, true).unwrap() else {
            panic!()
        };
        assert_eq!(chunk.into_owned(), expected);
    }
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();
}
use codec::llm::text::protocol::anthropic::response::sse::{
    AnthropicSseResponseDecoder, AnthropicSseResponseEncoder,
};
use codec::llm::text::protocol::copenai::response::sse::CompatibleOpenAISseResponseDecoder;

#[test]
fn encodes_text_and_cumulative_usage_with_one_byte_output() {
    let mut input = concat!(
        "data: {\"id\":\"msg_1\",\"created\":1,\"model\":\"claude\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hello\\nworld\"}}]}\n\n",
        "data: {\"id\":\"msg_1\",\"created\":1,\"model\":\"claude\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"id\":\"msg_1\",\"created\":1,\"model\":\"claude\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4,\"total_tokens\":7}}\n\n",
        "data: [DONE]\n\n",
    ).as_bytes();
    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut encoder = AnthropicSseResponseEncoder::new();
    let mut wire = Vec::new();
    while let DecoderStatus::Component(mut chunk) = decoder.next(&mut input, true).unwrap() {
        write(&mut encoder, Some(&mut chunk), &mut wire);
    }
    decoder.finish().unwrap();
    write(&mut encoder, None, &mut wire);
    <_ as Encoder<SSETextResponseComponent<&str>>>::finish(encoder).unwrap();

    let mut decoder = AnthropicSseResponseDecoder::new();
    let mut input = wire.as_slice();
    let mut text = String::new();
    let mut stops = 0;
    let mut tokens = None;
    while let DecoderStatus::Component(chunk) = decoder.next(&mut input, true).unwrap() {
        if let Some(Collection::Single(choice)) = chunk.choices() {
            if let Some(Content::Text(piece)) = choice.output.content {
                text.push_str(piece);
            }
            stops += usize::from(choice.native_finish_reason == Some("end_turn"));
        }
        if let Some(usage) = chunk.usage() {
            tokens = Some(usage.total_tokens);
        }
    }
    decoder.finish().unwrap();
    assert_eq!((text.as_str(), stops, tokens), ("hello\nworld", 1, Some(7)));
}

#[test]
fn encodes_terminal_provider_error() {
    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut input = b"data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"error\"}],\"error\":{\"code\":529,\"message\":\"busy\"}}\n\n".as_slice();
    let DecoderStatus::Component(mut chunk) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    let mut encoder = AnthropicSseResponseEncoder::new();
    let mut wire = Vec::new();
    write(&mut encoder, Some(&mut chunk), &mut wire);
    write(&mut encoder, None, &mut wire);
    <_ as Encoder<SSETextResponseComponent<&str>>>::finish(encoder).unwrap();
    let mut decoder = AnthropicSseResponseDecoder::new();
    let mut input = wire.as_slice();
    assert!(matches!(
        decoder.next(&mut input, true),
        Err(
            codec::llm::text::protocol::anthropic::response::sse::AnthropicSseResponseDecodeError::Provider {
                code: 529,
                ..
            }
        )
    ));
    assert!(input.is_empty());
}

fn write(
    encoder: &mut AnthropicSseResponseEncoder,
    mut chunk: Option<&mut SSETextResponseComponent<&str>>,
    wire: &mut Vec<u8>,
) {
    let mut output = [0];
    loop {
        match encoder.next(chunk.as_deref_mut(), &mut output).unwrap() {
            EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
            EncoderStatus::ComponentFinished { written } if chunk.is_some() => {
                wire.extend_from_slice(&output[..written]);
                break;
            }
            EncoderStatus::Finished { written } if chunk.is_none() => {
                wire.extend_from_slice(&output[..written]);
                break;
            }
            _ => panic!(),
        }
    }
}

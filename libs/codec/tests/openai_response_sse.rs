use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderError, EncoderStatus};
use codec::llm::text::component::{Collection, Content};
use codec::llm::text::protocol::openai_response::response::sse::{
    OpenAIResponseSseDecodeError, OpenAIResponseSseDecoder, OpenAIResponseSseEncoder,
    OpenAIResponseSseEvent as E, OutputPart,
};

const START: &str = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"in_progress\"}}\n\n";

#[test]
fn encodes_lifecycle_with_one_byte_output() {
    use codec::llm::text::component::{Message, ResponseMessage, ResponseMetadata, Role};
    let metadata = ResponseMetadata {
        id: "resp_1",
        created: Some(1),
        model: "demo",
        provider: None,
        system_fingerprint: None,
        service_tier: None,
    };
    let item = ResponseMessage {
        id: Some("msg_1"),
        refusal: None,
        message: Message {
            role: Role::Assistant,
            content: Some(Content::Text("hello\n")),
            tool_calls: None,
            tool_call_id: None,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: None,
        },
    };
    let items = [item];
    let mut encoder = OpenAIResponseSseEncoder::new();
    let mut output = [0];
    let mut wire = Vec::new();
    let mut bad = E::ItemAdded {
        output_index: 0,
        item_id: "msg_1",
    };
    assert_eq!(
        <_ as Encoder<E<'_, &str>>>::next(&mut encoder, Some(&mut bad), &mut output),
        Err(EncoderError::InvalidInput(
            "invalid Responses SSE lifecycle or output item"
        ))
    );
    for mut event in [
        E::Created(&metadata),
        E::ItemAdded {
            output_index: 0,
            item_id: "msg_1",
        },
        E::PartAdded {
            output_index: 0,
            content_index: 0,
            part: OutputPart::Text(""),
        },
        E::Delta {
            output_index: 0,
            content_index: 0,
            part: OutputPart::Text("hello\n"),
        },
        E::PartDone {
            output_index: 0,
            content_index: 0,
            part: OutputPart::Text("hello\n"),
        },
        E::ItemDone {
            output_index: 0,
            item: &items[0],
        },
        E::Completed {
            metadata: &metadata,
            output: &items,
            usage: None,
        },
    ] {
        loop {
            match encoder.next(Some(&mut event), &mut output).unwrap() {
                EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
                EncoderStatus::ComponentFinished { written } => {
                    wire.extend_from_slice(&output[..written]);
                    break;
                }
                EncoderStatus::Finished { .. } => panic!(),
            }
        }
    }
    assert!(matches!(
        <_ as Encoder<E<'_, &str>>>::next(&mut encoder, None, &mut output),
        Ok(EncoderStatus::Finished { written: 0 })
    ));
    <_ as Encoder<E<'_, &str>>>::finish(encoder).unwrap();

    let wire = std::str::from_utf8(&wire).unwrap();
    let payloads: Vec<serde_json::Value> = wire
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(payloads.len(), 8);
    for (index, payload) in payloads.iter().enumerate() {
        assert_eq!(payload["sequence_number"], index);
    }
    assert_eq!(payloads[4]["type"], "response.output_text.done");
    assert_eq!(payloads[4]["text"], "hello\n");
    assert_eq!(payloads[5]["type"], "response.content_part.done");
    assert_eq!(payloads[7]["response"]["output"][0]["id"], "msg_1");

    let mut decoder = OpenAIResponseSseDecoder::new();
    let mut input = wire.as_bytes();
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Component(_))
    ));
    let DecoderStatus::Component(delta) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert!(
        matches!(delta.choices, Collection::Single(choice) if choice.output.content == Some(Content::Text("hello\n")))
    );
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Component(_))
    ));
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();
}

#[test]
fn decodes_named_text_events_and_terminal_usage() {
    let stream = format!(
        "{START}{}",
        concat!(
            "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\n",
            "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"completed\",\"usage\":{\"input_tokens\":2,\"output_tokens\":1,\"total_tokens\":3}}}\n\n",
        )
    );
    for size in [1, 16, stream.len()] {
        let mut decoder = OpenAIResponseSseDecoder::new();
        let mut events = Vec::new();
        for mut input in stream.as_bytes().chunks(size) {
            while let DecoderStatus::Component(value) = decoder.next(&mut input, false).unwrap() {
                events.push(value.into_owned());
            }
            assert!(input.is_empty());
        }
        let [metadata, delta, terminal] = events.as_slice() else {
            panic!()
        };
        assert_eq!(metadata.metadata.id, "resp_1");
        let Collection::Single(choice) = &delta.choices else {
            panic!()
        };
        assert_eq!(choice.output.content, Some(Content::Text("hello".into())));
        assert_eq!(terminal.usage.as_ref().unwrap().total_tokens, 3);
        assert!(matches!(
            decoder.next(&mut &[][..], true),
            Ok(DecoderStatus::Finished)
        ));
        decoder.finish().unwrap();
    }
}

#[test]
fn distinguishes_failed_and_truncated_streams() {
    for terminal in ["failed", "incomplete"] {
        let mut decoder = OpenAIResponseSseDecoder::new();
        let mut input = START.as_bytes();
        assert!(matches!(
            decoder.next(&mut input, false),
            Ok(DecoderStatus::Component(_))
        ));
        let event = format!(
            "data: {{\"type\":\"response.{terminal}\",\"response\":{{\"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"{terminal}\"}}}}\n\n"
        );
        let DecoderStatus::Component(component) =
            decoder.next(&mut event.as_bytes(), true).unwrap()
        else {
            panic!()
        };
        assert!(component.error.is_some());
        decoder.finish().unwrap();
    }
    let mut decoder = OpenAIResponseSseDecoder::new();
    let mut input = START.as_bytes();
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Component(_))
    ));
    assert!(matches!(
        decoder.next(&mut input, true),
        Err(OpenAIResponseSseDecodeError::IncompleteStream)
    ));
}

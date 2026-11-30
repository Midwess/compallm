use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderError, EncoderStatus};
use codec::llm::text::component::{Collection, Content};
use codec::llm::text::protocol::openai_response::response::sse::{
    OpenAIResponseSseDecodeError, OpenAIResponseSseDecoder, OpenAIResponseSseEncoder,
    OpenAIResponseSseEvent as E, OutputPart,
};

const START: &str = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"in_progress\"}}\n\n";

#[test]
fn forwards_original_completion_through_small_output_windows() {
    let wire = format!(
        "{START}event: response.completed\r\ndata: {{\"type\":\"response.completed\",\"response\":{{\"output\":[{{\"text\":\"{}\"}}],\"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"completed\"}}}}\r\n\r\n: trailer\r\n",
        "x".repeat(9 * 1024 * 1024)
    );
    let mut decoder = OpenAIResponseSseDecoder::new();
    let mut output = [0; 1024];
    let mut offset = 0;
    let mut completed = false;
    let mut input = wire.as_bytes();
    loop {
        let (status, written) = decoder
            .next_forwarded(&mut input, true, &mut output)
            .unwrap();
        assert_eq!(output[..written], wire.as_bytes()[offset..offset + written]);
        offset += written;
        match status {
            DecoderStatus::Component(
                codec::llm::text::component::SSETextResponseComponent::Completed { .. },
            ) => completed = true,
            DecoderStatus::Finished => break,
            _ => assert!(written > 0),
        }
    }
    assert!(completed);
    assert_eq!(offset, wire.len());
    decoder.finish().unwrap();
}

#[test]
fn named_delta_skips_large_unused_fields_before_emitting() {
    const ITEM: &[u8] = b"data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n";
    let mut decoder = OpenAIResponseSseDecoder::new();
    assert!(matches!(
        decoder.next(&mut START.as_bytes(), false),
        Ok(DecoderStatus::Component(_))
    ));
    assert!(matches!(
        decoder.next(&mut &*ITEM, false),
        Ok(DecoderStatus::NeedInput)
    ));

    let ignored = "0,".repeat(525_000);
    let wire = format!(
        "event: response.output_text.delta\ndata: {{\"ignored\":[{ignored}0],\"delta\":\"hello\\n\",\n\
                        data: \"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0}}\n"
    );
    assert!(wire.len() > 1024 * 1024);
    let measured = allocation::AllocationMeasurement::start();
    for mut input in wire.as_bytes().chunks(16_384) {
        assert!(matches!(
            decoder.next(&mut input, false),
            Ok(DecoderStatus::NeedInput)
        ));
    }
    let mut end = b"\n".as_slice();
    let DecoderStatus::Component(delta) = decoder.next(&mut end, false).unwrap() else {
        panic!("expected delta after blank line")
    };
    let Some(Collection::Single(choice)) = delta.choices() else {
        panic!("expected one choice")
    };
    assert_eq!(choice.output.content, Some(Content::Text("hello\n")));
    let count = measured.snapshot();
    drop(measured);
    assert_eq!(
        count.allocations + count.reallocations + count.requested_bytes,
        0
    );

    let mut malformed = b"event: response.refusal.delta\ndata: {\"type\":\"response.refusal.delta\",\"delta\":\"no\",\"output_index\":0} {}\n\n".as_slice();
    assert!(decoder.next(&mut malformed, false).is_err());
}

#[test]
fn skips_large_completion_output_and_keeps_usage_after_it() {
    let output = "x]{}\\\"".repeat(190_000);
    let completion = format!(
        "event: response.completed\r\ndata: {{\"type\":\"response.completed\",\"response\":{{\"output\":[{{\"type\":\"message\",\"text\":\"{output}\"}}],\r\ndata: \"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"completed\",\"usage\":{{\"input_tokens\":2,\"output_tokens\":1,\"total_tokens\":3}}}}}}\r\n\r\n"
    );
    assert!(completion.len() > 1024 * 1024);
    for size in [1, 16_384, completion.len()] {
        let mut decoder = OpenAIResponseSseDecoder::new();
        assert!(matches!(
            decoder.next(&mut START.as_bytes(), false),
            Ok(DecoderStatus::Component(_))
        ));
        let mut completions = 0;
        let measured = allocation::AllocationMeasurement::start();
        for mut input in completion.as_bytes().chunks(size) {
            while let DecoderStatus::Component(component) = decoder.next(&mut input, false).unwrap()
            {
                let codec::llm::text::component::SSETextResponseComponent::Completed {
                    usage, ..
                } = component
                else {
                    panic!("expected neutral completion")
                };
                assert_eq!(usage.unwrap().total_tokens, 3);
                completions += 1;
            }
        }
        let count = measured.snapshot();
        drop(measured);
        assert_eq!(
            count.allocations + count.reallocations + count.requested_bytes,
            0
        );
        assert_eq!(completions, 1);
        decoder.finish().unwrap();
    }
}

#[test]
fn data_only_completion_can_exceed_the_header_limit() {
    let mut decoder = OpenAIResponseSseDecoder::new();
    assert!(matches!(
        decoder.next(&mut START.as_bytes(), false),
        Ok(DecoderStatus::Component(_))
    ));
    let mut prefix =
        b"data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"text\":\"".as_slice();
    assert!(matches!(
        decoder.next(&mut prefix, false),
        Ok(DecoderStatus::NeedInput)
    ));
    let text = [b'x'; 16_384];
    for _ in 0..513 {
        assert!(matches!(
            decoder.next(&mut text.as_slice(), false),
            Ok(DecoderStatus::NeedInput)
        ));
    }
    let mut suffix = b"\"}],\"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"completed\",\"usage\":{\"input_tokens\":2,\"output_tokens\":1,\"total_tokens\":3}}}\n\n".as_slice();
    let DecoderStatus::Component(
        codec::llm::text::component::SSETextResponseComponent::Completed { usage, .. },
    ) = decoder.next(&mut suffix, true).unwrap()
    else {
        panic!()
    };
    assert_eq!(usage.unwrap().total_tokens, 3);
    decoder.finish().unwrap();
}

#[test]
fn rejects_mismatched_brackets_in_skipped_completion_output() {
    let mut decoder = OpenAIResponseSseDecoder::new();
    assert!(matches!(
        decoder.next(&mut START.as_bytes(), false),
        Ok(DecoderStatus::Component(_))
    ));
    let mut input = b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"output\":[{]}}\n\n".as_slice();
    assert!(matches!(
        decoder.next(&mut input, true),
        Err(OpenAIResponseSseDecodeError::InvalidEvent(_))
    ));
}

#[test]
fn encodes_function_and_reasoning_lifecycles_with_one_byte_output() {
    use codec::llm::text::component::TextResponseComponent;
    use codec::llm::text::protocol::openai_response::response::text::OpenAIResponseTextDecoder;

    let mut input = br#"{"object":"response","id":"resp_1","created_at":1,"model":"demo","status":"completed","output":[{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"brief"}],"encrypted_content":"opaque"},{"type":"function_call","id":"fc_1","call_id":"call_1","name":"lookup","arguments":"{\"x\":1}","status":"completed"}]}"#.as_slice();
    let mut decoder = OpenAIResponseTextDecoder::new();
    let mut items = Vec::new();
    let mut metadata = None;
    while let DecoderStatus::Component(value) = decoder.next(&mut input, true).unwrap() {
        match value.into_owned() {
            TextResponseComponent::Choice(choice) => items.push(choice.output),
            TextResponseComponent::Metadata(value) => metadata = Some(value),
            _ => panic!(),
        }
    }
    decoder.finish().unwrap();
    let metadata = metadata.unwrap();
    let mut encoder = OpenAIResponseSseEncoder::new();
    let mut wire = Vec::new();
    let mut byte = [0];
    for mut event in [
        E::Created(&metadata),
        E::ReasoningAdded {
            output_index: 0,
            item_id: "rs_1",
        },
        E::SummaryAdded {
            output_index: 0,
            summary_index: 0,
        },
        E::SummaryDelta {
            output_index: 0,
            summary_index: 0,
            text: "brief",
        },
        E::SummaryDone {
            output_index: 0,
            summary_index: 0,
            text: "brief",
        },
        E::ItemDone {
            output_index: 0,
            item: &items[0],
        },
        E::FunctionAdded {
            output_index: 1,
            item_id: "fc_1",
            call_id: "call_1",
            name: "lookup",
        },
        E::FunctionDelta {
            output_index: 1,
            arguments: "{\"x\":",
        },
        E::FunctionDelta {
            output_index: 1,
            arguments: "1}",
        },
        E::FunctionDone {
            output_index: 1,
            arguments: "{\"x\":1}",
        },
        E::ItemDone {
            output_index: 1,
            item: &items[1],
        },
        E::Completed {
            metadata: &metadata,
            output: &items,
            usage: None,
        },
    ] {
        loop {
            match encoder.next(Some(&mut event), &mut byte).unwrap() {
                EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&byte[..written]),
                EncoderStatus::ComponentFinished { written } => {
                    wire.extend_from_slice(&byte[..written]);
                    break;
                }
                EncoderStatus::Finished { .. } => panic!(),
            }
        }
    }
    assert_eq!(
        <_ as Encoder<E<'_, String>>>::next(&mut encoder, None, &mut byte).unwrap(),
        EncoderStatus::Finished { written: 0 }
    );
    <_ as Encoder<E<'_, String>>>::finish(encoder).unwrap();
    let payloads: Vec<serde_json::Value> = std::str::from_utf8(&wire)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(payloads.len(), 13);
    for (index, payload) in payloads.iter().enumerate() {
        assert_eq!(payload["sequence_number"], index);
    }
    assert_eq!(payloads[4]["type"], "response.reasoning_summary_text.done");
    assert_eq!(payloads[5]["part"]["text"], "brief");
    assert_eq!(payloads[10]["name"], "lookup");
    assert_eq!(payloads[10]["arguments"], "{\"x\":1}");
    assert_eq!(
        payloads[12]["response"]["output"][0]["encrypted_content"],
        "opaque"
    );

    let mut decoder = OpenAIResponseSseDecoder::new();
    let mut input = wire.as_slice();
    let mut count = 0;
    while let DecoderStatus::Component(_) = decoder.next(&mut input, true).unwrap() {
        count += 1;
    }
    decoder.finish().unwrap();
    assert_eq!(count, 7);
}

#[test]
fn decodes_function_fragments_and_reasoning_without_replaying_done_snapshots() {
    use codec::llm::text::component::ReasoningDetailContent;
    let stream = format!(
        "{START}{}",
        concat!(
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":0,\"summary_index\":0,\"item_id\":\"rs_1\",\"delta\":\"brief\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"encrypted_content\":\"opaque\"}}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"item_id\":\"fc_1\",\"delta\":\"{\\\"x\\\":\"}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"item_id\":\"fc_1\",\"delta\":\"1}\"}\n\n",
            "data: {\"type\":\"response.function_call_arguments.done\",\"output_index\":1,\"arguments\":\"{\\\"x\\\":1}\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"arguments\":\"{\\\"x\\\":1}\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"model\":\"demo\",\"created_at\":1,\"status\":\"completed\"}}\n\n",
        )
    );
    let (start, rest) = stream.split_at(START.len());
    let mut decoder = OpenAIResponseSseDecoder::new();
    assert!(matches!(
        decoder.next(&mut start.as_bytes(), false),
        Ok(DecoderStatus::Component(_))
    ));
    assert!(decoder.next(&mut rest.as_bytes(), false).is_err());

    let stream = format!(
        "{START}data: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"type\":\"reasoning\",\"id\":\"rs_1\"}}}}\n\n{rest}"
    );
    let mut decoder = OpenAIResponseSseDecoder::new();
    let mut fragments = Vec::new();
    let mut reasoning = Vec::new();
    for mut input in stream.as_bytes().chunks(1) {
        while let DecoderStatus::Component(chunk) = decoder.next(&mut input, false).unwrap() {
            if let Some(Collection::Single(choice)) = chunk.choices() {
                if let Some(Collection::Single(call)) = &choice.output.tool_calls {
                    fragments.push((
                        call.id.map(str::to_owned),
                        call.arguments.map(str::to_owned),
                    ));
                }
                if let Some(Collection::Single(detail)) = &choice.output.reasoning_details {
                    reasoning.push(detail.clone().map_text(str::to_owned).content);
                }
            }
        }
    }
    decoder.finish().unwrap();
    assert_eq!(
        fragments,
        [
            (Some("call_1".into()), None),
            (None, Some("{\"x\":".into())),
            (None, Some("1}".into()))
        ]
    );
    assert_eq!(
        reasoning,
        [
            ReasoningDetailContent::Summary {
                summary: "brief".into()
            },
            ReasoningDetailContent::Encrypted {
                data: "opaque".into()
            }
        ]
    );
}

#[test]
fn encodes_lifecycle_with_one_byte_output() {
    use codec::json::JsonView;
    use codec::llm::text::component::{
        CitationFormat, IncompleteReason, Message, ObjectMessage, ResponseMessage,
        ResponseMetadata, Role,
    };
    let source = r#"{"type":"url_citation","url":"https://example.com","title":"Example","start_index":0,"end_index":5}"#;
    let annotation = JsonView::try_from(source).unwrap();
    let array = format!("[{source}]");
    let annotations = JsonView::try_from(array.as_str()).unwrap();
    let logprobs =
        JsonView::try_from(r#"[{"token":"hello","logprob":-0.1,"bytes":[104],"top_logprobs":[]}]"#)
            .unwrap();
    let metadata = ResponseMetadata {
        incomplete: Some(IncompleteReason::OutputLimit),
        id: "resp_1",
        created: Some(1),
        model: "demo",
        provider: None,
        system_fingerprint: None,
        service_tier: None,
    };
    let item = ResponseMessage {
        incomplete: true,
        id: Some("msg_1"),
        refusal: None,
        message: Message {
            role: Role::Assistant,
            content: Some(Content::Object(ObjectMessage::ScoredText {
                text: "hello\n",
                citations: Some(annotations),
                logprobs,
                format: CitationFormat::OpenAIResponses,
            })),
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
            part: OutputPart::ScoredText {
                text: "hello\n",
                annotations: None,
                logprobs,
            },
        },
        E::AnnotationAdded {
            output_index: 0,
            content_index: 0,
            annotation_index: 0,
            annotation,
        },
        E::PartDone {
            output_index: 0,
            content_index: 0,
            part: OutputPart::ScoredText {
                text: "hello\n",
                annotations: Some(annotations),
                logprobs,
            },
        },
        E::ItemDone {
            output_index: 0,
            item: &items[0],
        },
        E::Incomplete {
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
    assert_eq!(payloads.len(), 9);
    for (index, payload) in payloads.iter().enumerate() {
        assert_eq!(payload["sequence_number"], index);
    }
    assert_eq!(payloads[4]["type"], "response.output_text.annotation.added");
    assert_eq!(payloads[5]["text"], "hello\n");
    assert_eq!(payloads[6]["part"]["annotations"][0]["title"], "Example");
    assert_eq!(
        payloads[8]["response"]["output"][0]["content"][0]["annotations"][0]["title"],
        "Example"
    );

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
        matches!(delta.choices(), Some(Collection::Single(choice)) if choice.output.content == Some(Content::Text("hello\n")) && choice.logprobs == Some(logprobs))
    );
    let DecoderStatus::Component(chunk) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    let Some(Collection::Single(choice)) = chunk.choices() else {
        panic!()
    };
    let citation = choice.output.citation.as_ref().unwrap();
    assert_eq!(choice.output.content_index, Some(0));
    assert_eq!(citation.index, Some(0));
    assert_eq!(citation.value.as_ref(), source);
    let DecoderStatus::Component(terminal) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert_eq!(
        terminal.metadata().incomplete,
        Some(IncompleteReason::OutputLimit)
    );
    assert!(terminal.error().is_none());
    assert_eq!(payloads[8]["response"]["status"], "incomplete");
    assert_eq!(payloads[8]["response"]["output"][0]["status"], "incomplete");
    assert_eq!(
        payloads[8]["response"]["output"][0]["content"][0]["logprobs"][0]["token"],
        "hello"
    );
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
        assert_eq!(metadata.metadata().id, "resp_1");
        let Some(Collection::Single(choice)) = delta.choices() else {
            panic!()
        };
        assert_eq!(choice.output.content, Some(Content::Text("hello".into())));
        assert_eq!(terminal.usage().unwrap().total_tokens, 3);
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
        assert_eq!(component.error().is_some(), terminal == "failed");
        assert_eq!(
            component.metadata().incomplete.is_some(),
            terminal == "incomplete"
        );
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
#[path = "support/allocation.rs"]
mod allocation;

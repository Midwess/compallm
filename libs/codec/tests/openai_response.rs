#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::openai_response::request::{
    OpenAIResponseRequestDecoder, OpenAIResponseRequestEncoder,
};

#[test]
fn request_round_trip() {
    let body = br#"{
  "model": "gpt-4o",
  "previous_response_id": "resp_123",
  "store": false,
  "include": ["reasoning.encrypted_content"],
  "instructions": "You are a helpful assistant.",
  "input": [
    {
      "role": "user",
      "content": "Can you check the weather and analyze the reasoning?"
    },
    {
      "role": "assistant",
      "content": "Let me check the weather for you."
    },
    {
      "type": "function_call",
      "call_id": "call_abc123",
      "name": "get_weather",
      "arguments": "{\"location\": \"Boston, MA\"}"
    },
    {
      "type": "function_call_output",
      "call_id": "call_abc123",
      "output": "{\"temperature\": 72, \"condition\": \"Sunny\"}"
    }
  ],
  "tools": [
    {
      "type": "function",
      "name": "get_weather",
      "description": "Get the current weather for a given location.",
      "parameters": {
        "type": "object",
        "properties": {
          "location": {
            "type": "string"
          }
        },
        "required": [
          "location"
        ]
      },
      "strict": true
    }
  ],
  "tool_choice": "auto",
  "parallel_tool_calls": true,
  "max_output_tokens": 1500,
  "top_p": 1.0,
  "text": {
    "format": {
      "type": "json_schema",
      "name": "weather_response",
      "description": "Schema for weather output",
      "strict": true,
      "schema": {
        "type": "object",
        "properties": {
          "temp": {
            "type": "number"
          }
        },
        "required": [
          "temp"
        ]
      }
    }
  },
  "reasoning": {"effort": "medium"},
  "stream": true
}"#;
    request_profile::round_trip(
        "openai_response",
        body,
        OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
        OpenAIResponseRequestEncoder::new(JsonEncoder::new(), Default::default()),
        17,
    );
    request_profile::assert_fragmented_matches(body, || {
        OpenAIResponseRequestDecoder::new(JsonDecoder::new())
    });
}

#[path = "support/response.rs"]
mod response;

#[test]
fn conversation_accepts_an_object_and_encodes_its_id() {
    let body = br#"{"model":"demo","conversation":{"id":"conv_123"},"include":[]}"#;
    request_profile::round_trip_with_expected(
        "Responses conversation",
        body,
        OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
        OpenAIResponseRequestEncoder::new(JsonEncoder::new(), Default::default()),
        3,
        &serde_json::json!({"model":"demo","conversation":"conv_123","include":[]}),
    );
    request_profile::assert_fragmented_matches(body, || {
        OpenAIResponseRequestDecoder::new(JsonDecoder::new())
    });
}

#[test]
fn conversation_conflicts_with_previous_response_id() {
    use codec::decoder::{Decoder, DecoderStatus};
    use codec::encoder::{Encoder, EncoderStatus};
    use codec::llm::text::component::TextRequestComponent as C;

    for mut input in [
        br#"{"model":"demo","input":"Hello","conversation":"conv_1","previous_response_id":"resp_1"}"#.as_slice(),
        br#"{"model":"demo","input":"Hello","previous_response_id":"resp_1","conversation":{"id":"conv_1"}}"#.as_slice(),
    ] {
        let mut decoder = OpenAIResponseRequestDecoder::new(JsonDecoder::new());
        loop {
            match decoder.next(&mut input, true) {
                Ok(DecoderStatus::Component(_)) => continue,
                Err(codec::decoder::DecoderError::InvalidInput(_)) => break,
                other => panic!("expected conflicting continuation IDs, got {other:?}"),
            }
        }
    }

    let mut encoder = OpenAIResponseRequestEncoder::new(JsonEncoder::new(), Default::default());
    let mut output = [0; 128];
    assert!(matches!(
        encoder.next(Some(&mut C::ConversationId("conv_1")), &mut output),
        Ok(EncoderStatus::ComponentFinished { .. })
    ));
    assert!(
        encoder
            .next(Some(&mut C::PreviousResponseId("resp_1")), &mut output)
            .is_err()
    );
}

#[test]
fn summary_only_reasoning_request_round_trip() {
    let body = br#"{"model":"demo","input":[{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"First step."},{"type":"summary_text","text":"Second step."}]},{"role":"user","content":"Continue."}]}"#;
    request_profile::round_trip(
        "openai summary-only reasoning request",
        body,
        OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
        OpenAIResponseRequestEncoder::new(JsonEncoder::new(), Default::default()),
        3,
    );
    request_profile::assert_fragmented_matches(body, || {
        OpenAIResponseRequestDecoder::new(JsonDecoder::new())
    });
}

#[test]
fn encrypted_response_reasoning_replays_with_default_configuration() {
    use codec::encoder::{Encoder, EncoderStatus};
    use codec::llm::text::component::TextRequestComponent as Request;
    use codec::llm::text::component::TextResponseComponent as Text;

    let body = br#"{"object":"response","id":"resp_1","created_at":1,"model":"demo","status":"completed","output":[{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"brief"}],"encrypted_content":"opaque+/="}]}"#;
    let mut encoder = OpenAIResponseRequestEncoder::new(JsonEncoder::new(), Default::default());
    let mut wire = Vec::new();
    let mut write = |mut component: Option<&mut Request<&str>>| {
        let mut buffer = [0; 7];
        loop {
            match encoder.next(component.as_deref_mut(), &mut buffer).unwrap() {
                EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&buffer[..written]),
                EncoderStatus::ComponentFinished { written }
                | EncoderStatus::Finished { written } => {
                    wire.extend_from_slice(&buffer[..written]);
                    break;
                }
            }
        }
    };
    write(Some(&mut Request::Model("demo")));
    response::decode(OpenAIResponseTextDecoder::new(), body, 7, |component| {
        if let Text::Choice(choice) = component {
            write(Some(&mut Request::Message(choice.output.message)));
        }
    })
    .unwrap();
    let user = br#"{"model":"demo","input":[{"role":"user","content":"Continue."}]}"#;
    response::decode(
        OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
        user,
        7,
        |mut component| {
            if matches!(component, Request::Message(_)) {
                write(Some(&mut component));
            }
        },
    )
    .unwrap();
    write(None);
    encoder.finish().unwrap();
    let actual: serde_json::Value = serde_json::from_slice(&wire).unwrap();
    let expected = serde_json::json!({"model":"demo","input":[
        {"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"brief"}],"encrypted_content":"opaque+/="},
        {"role":"user","content":"Continue."}
    ]});
    assert_eq!(actual, expected);
    request_profile::round_trip(
        "openai encrypted reasoning request",
        &wire,
        OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
        OpenAIResponseRequestEncoder::new(JsonEncoder::new(), Default::default()),
        3,
    );
    request_profile::round_trip_with_expected(
        "Responses reasoning to compatible Chat",
        &wire,
        OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
        codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestEncoder::new(
            JsonEncoder::new(),
            Default::default(),
        ),
        3,
        &serde_json::json!({"model":"demo","messages":[
            {"role":"assistant","reasoning_details":[
                {"type":"reasoning.summary","format":"openai-responses-v1","summary":"brief"},
                {"type":"reasoning.encrypted","format":"openai-responses-v1","id":"rs_1","data":"opaque+/="}
            ]},
            {"role":"user","content":"Continue."}
        ]}),
    );
}

use codec::llm::text::protocol::openai_response::response::{sse::*, text::*};

const RESPONSES_JSON: &[u8] = br#"{"object":"response","id":"resp_1","created_at":1,"model":"demo","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","id":"msg_1","status":"incomplete","role":"assistant","content":[{"type":"output_text","text":"partial","annotations":[{"type":"file_citation","file_id":"file_1","filename":"source.txt","index":0}],"logprobs":[{"token":"partial","logprob":-0.5}]}]},{"type":"message","id":"msg_2","status":"completed","role":"assistant","content":[{"type":"refusal","refusal":"no"}]},{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"brief"}],"encrypted_content":"opaque"},{"type":"function_call","id":"fc_1","call_id":"call_1","name":"lookup","arguments":"{\"q\":1}","status":"completed"}],"usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}}"#;

const RESPONSES_ERROR: &[u8] = br#"{"error":{"code":"rate_limit_exceeded","message":"busy"}}"#;

#[test]
fn json_response_round_trip() {
    response::json_roundtrip::<OpenAIResponseTextDecoder, OpenAIResponseTextEncoder>(
        RESPONSES_JSON,
        RESPONSES_ERROR,
    );
}

#[test]
fn incomplete_reason_can_arrive_before_completion_status() {
    use codec::llm::text::component::{CompletionStatus, ResponseScope};

    let body = br#"{"object":"response","id":"resp_1","created_at":1,"model":"demo","incomplete_details":{"reason":"max_output_tokens"},"output":[],"status":"incomplete"}"#;
    let mut completion = Vec::new();
    decode(OpenAIResponseTextDecoder::new(), body, 1, |component| {
        if matches!(
            component,
            Text::CompletionStatus { .. } | Text::IncompleteReason { .. }
        ) {
            completion.push(component.into_owned());
        }
    })
    .unwrap();
    assert_eq!(
        completion,
        [
            Text::IncompleteReason {
                scope: ResponseScope::Response,
                reason: IncompleteReason::OutputLimit
            },
            Text::CompletionStatus {
                scope: ResponseScope::Response,
                status: CompletionStatus::Incomplete
            },
        ]
    );
    response::json_roundtrip::<OpenAIResponseTextDecoder, OpenAIResponseTextEncoder>(
        body,
        RESPONSES_ERROR,
    );
}

#[test]
fn single_chat_choice_length_maps_to_incomplete_responses_status() {
    use codec::encoder::Encoder;
    use codec::llm::text::protocol::copenai::response::text::CompatibleOpenAITextResponseDecoder;

    let chat = br#"{"object":"chat.completion","id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"message":{"role":"assistant","content":"partial"},"finish_reason":"length"}]}"#;
    let mut encoder = OpenAIResponseTextEncoder::new();
    let mut wire = Vec::new();
    decode(
        CompatibleOpenAITextResponseDecoder::new(),
        chat,
        7,
        |mut component| {
            if let Text::Choice(choice) = &mut component {
                choice.output.id = Some("msg_1");
            }
            response::write_component(&mut encoder, Some(&mut component), 11, &mut wire);
        },
    )
    .unwrap();
    response::write_component::<Text<&str>>(&mut encoder, None, 11, &mut wire);
    <OpenAIResponseTextEncoder as Encoder<Text<&str>>>::finish(encoder).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(body["status"], "incomplete");
    assert_eq!(body["incomplete_details"]["reason"], "max_output_tokens");
    assert_eq!(body["output"][0]["status"], "incomplete");
    assert_eq!(body["output"][0]["content"][0]["text"], "partial");
}

use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::Encoder;
use codec::llm::text::component::{Collection, Content, SSETextResponseComponent as Stream};
use codec::llm::text::component::{IncompleteReason, ResponseError, TextResponseComponent as Text};
use response::{WINDOWS, decode, events, write_component};
use serde_json::Value;
use std::io::Read;

fn forward_responses(
    mut source: &[u8],
    (read_size, write_size): (usize, usize),
) -> Result<Vec<u8>, OpenAIResponseSseDecodeError> {
    let mut decoder = OpenAIResponseSseDecoder::new();
    let mut wire = Vec::new();
    let mut output = [0; 16 * 1024];
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = source.read(&mut buffer[..read_size]).unwrap();
        let mut input = &buffer[..count];
        loop {
            let (status, written) =
                decoder.next_forwarded(&mut input, count == 0, &mut output[..write_size])?;
            wire.extend_from_slice(&output[..written]);
            if status == DecoderStatus::Finished {
                assert!(input.is_empty() && source.is_empty());
                decoder.finish()?;
                return Ok(wire);
            }
            if input.is_empty() && status == DecoderStatus::NeedInput {
                assert!(count != 0);
                break;
            }
            assert!(written > 0);
        }
    }
}

#[test]
fn responses_sse_lifecycle_reaches_client_through_raw_forwarding() {
    use OpenAIResponseSseEvent as Event;

    enum Outcome {
        Completed,
        Incomplete,
        Failed,
    }

    let body = br#"{"object":"response","id":"resp_1","created_at":1,"model":"demo","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","id":"msg_1","status":"incomplete","role":"assistant","content":[{"type":"output_text","text":"partial"}]}],"usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}}"#;
    let mut meta = None;
    let mut usage = None;
    let mut items = Vec::new();
    decode(
        OpenAIResponseTextDecoder::new(),
        body,
        7,
        |component| match component.into_owned() {
            Text::Metadata(value) => meta = Some(value),
            Text::Usage(value) => usage = Some(value),
            Text::Choice(value) => items.push(value.output),
            Text::CompletionStatus { .. } | Text::IncompleteReason { .. } => {}
            other => panic!("unexpected snapshot component: {other:?}"),
        },
    )
    .unwrap();
    let mut meta = meta.unwrap();
    let error = ResponseError {
        code: 500,
        message: String::from("busy"),
        metadata: None,
    };

    for (read_size, write_size) in WINDOWS {
        for outcome in [Outcome::Completed, Outcome::Incomplete, Outcome::Failed] {
            let incomplete = matches!(outcome, Outcome::Incomplete);
            meta.incomplete = incomplete.then_some(IncompleteReason::OutputLimit);
            items[0].incomplete = incomplete;
            let mut encoder = OpenAIResponseSseEncoder::new();
            let mut source = Vec::new();
            for mut event in [
                Event::Created(&meta),
                Event::ItemAdded {
                    output_index: 0,
                    item_id: "msg_1",
                },
                Event::PartAdded {
                    output_index: 0,
                    content_index: 0,
                    part: OutputPart::Text(""),
                },
                Event::Delta {
                    output_index: 0,
                    content_index: 0,
                    part: OutputPart::Text("partial"),
                },
                Event::PartDone {
                    output_index: 0,
                    content_index: 0,
                    part: OutputPart::Text("partial"),
                },
                Event::ItemDone {
                    output_index: 0,
                    item: &items[0],
                },
            ] {
                write_component(&mut encoder, Some(&mut event), write_size, &mut source);
            }
            assert!(matches!(
                forward_responses(&source, (read_size, write_size)),
                Err(OpenAIResponseSseDecodeError::IncompleteStream)
            ));
            let mut terminal = match outcome {
                Outcome::Completed => Event::Completed {
                    metadata: &meta,
                    output: &items,
                    usage: usage.as_ref(),
                },
                Outcome::Incomplete => Event::Incomplete {
                    metadata: &meta,
                    output: &items,
                    usage: usage.as_ref(),
                },
                Outcome::Failed => Event::Error(&error),
            };
            write_component(&mut encoder, Some(&mut terminal), write_size, &mut source);
            write_component::<Event<'_, String>>(&mut encoder, None, write_size, &mut source);
            <_ as Encoder<Event<'_, String>>>::finish(encoder).unwrap();
            let wire = forward_responses(&source, (read_size, write_size)).unwrap();
            assert_eq!(wire, source);

            let components = events::<OpenAIResponseSseDecoder>(&wire, 7).unwrap();
            let [Stream::Metadata(metadata), delta, terminal] = components.as_slice() else {
                panic!("unexpected client components: {components:?}");
            };
            assert_eq!(metadata.id, "resp_1");
            assert!(matches!(delta.choices(), Some(Collection::Single(choice))
                if matches!(&choice.output.content, Some(Content::Text(text)) if text == "partial")));
            if matches!(outcome, Outcome::Failed) {
                assert_eq!(terminal.error().unwrap().message, "busy");
            } else {
                assert!(matches!(terminal, Stream::Completed { .. }));
                assert_eq!(terminal.metadata().incomplete, meta.incomplete);
                assert_eq!(terminal.usage().unwrap().total_tokens, 5);
                let snapshot = std::str::from_utf8(&wire)
                    .unwrap()
                    .lines()
                    .rev()
                    .find_map(|line| line.strip_prefix("data: "))
                    .unwrap();
                let terminal_wire: Value = serde_json::from_str(snapshot).unwrap();
                assert_eq!(
                    terminal_wire["response"]["output"][0]["content"][0]["text"],
                    "partial"
                );
            }
        }
    }
}

#[test]
fn responses_sse_round_trips_annotations_refusal_reasoning_and_tool_calls() {
    use OpenAIResponseSseEvent as E;
    use codec::json::JsonView;

    let mut items = Vec::new();
    let mut metadata = None;
    let mut usage = None;
    decode(
        OpenAIResponseTextDecoder::new(),
        RESPONSES_JSON,
        7,
        |component| match component.into_owned() {
            Text::Choice(choice) => items.push(choice.output),
            Text::Metadata(value) => metadata = Some(value),
            Text::Usage(value) => usage = Some(value),
            _ => {}
        },
    )
    .unwrap();
    let mut metadata = metadata.unwrap();
    metadata.incomplete = Some(IncompleteReason::OutputLimit);
    let annotation = JsonView::try_from(
        r#"{"type":"file_citation","file_id":"file_1","filename":"source.txt","index":0}"#,
    )
    .unwrap();
    let annotations = JsonView::try_from(
        r#"[{"type":"file_citation","file_id":"file_1","filename":"source.txt","index":0}]"#,
    )
    .unwrap();
    let logprobs = JsonView::try_from(r#"[{"token":"partial","logprob":-0.5}]"#).unwrap();

    for (read_size, write_size) in WINDOWS {
        let mut encoder = OpenAIResponseSseEncoder::new();
        let mut source = Vec::with_capacity(16 * 1024);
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
                    text: "partial",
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
                    text: "partial",
                    annotations: Some(annotations),
                    logprobs,
                },
            },
            E::ItemDone {
                output_index: 0,
                item: &items[0],
            },
            E::ItemAdded {
                output_index: 1,
                item_id: "msg_2",
            },
            E::PartAdded {
                output_index: 1,
                content_index: 0,
                part: OutputPart::Refusal(""),
            },
            E::Delta {
                output_index: 1,
                content_index: 0,
                part: OutputPart::Refusal("no"),
            },
            E::PartDone {
                output_index: 1,
                content_index: 0,
                part: OutputPart::Refusal("no"),
            },
            E::ItemDone {
                output_index: 1,
                item: &items[1],
            },
            E::ReasoningAdded {
                output_index: 2,
                item_id: "rs_1",
            },
            E::SummaryAdded {
                output_index: 2,
                summary_index: 0,
            },
            E::SummaryDelta {
                output_index: 2,
                summary_index: 0,
                text: "brief",
            },
            E::SummaryDone {
                output_index: 2,
                summary_index: 0,
                text: "brief",
            },
            E::ItemDone {
                output_index: 2,
                item: &items[2],
            },
            E::FunctionAdded {
                output_index: 3,
                item_id: "fc_1",
                call_id: "call_1",
                name: "lookup",
            },
            E::FunctionDelta {
                output_index: 3,
                arguments: r#"{"q":"#,
            },
            E::FunctionDelta {
                output_index: 3,
                arguments: "1}",
            },
            E::FunctionDone {
                output_index: 3,
                arguments: r#"{"q":1}"#,
            },
            E::ItemDone {
                output_index: 3,
                item: &items[3],
            },
            E::Incomplete {
                metadata: &metadata,
                output: &items,
                usage: usage.as_ref(),
            },
        ] {
            write_component(&mut encoder, Some(&mut event), write_size, &mut source);
        }
        write_component::<E<'_, String>>(&mut encoder, None, write_size, &mut source);
        <_ as Encoder<E<'_, String>>>::finish(encoder).unwrap();
        let events = events::<OpenAIResponseSseDecoder>(&source, read_size).unwrap();
        assert_eq!(events.last().unwrap().usage().unwrap().total_tokens, 5);
        assert!(matches!(events.last().unwrap(), Stream::Completed { .. }));
        assert_eq!(
            forward_responses(&source, (read_size, write_size)).unwrap(),
            source
        );
    }
}

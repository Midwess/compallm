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

const RESPONSES_JSON: &[u8] = br#"{"object":"response","id":"resp_1","created_at":1,"model":"demo","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","id":"msg_1","status":"incomplete","role":"assistant","content":[{"type":"output_text","text":"partial","annotations":[{"type":"file_citation","file_id":"file_1","filename":"source.txt","index":0}],"logprobs":[{"token":"partial","logprob":-0.5}]}]},{"type":"message","id":"msg_2","status":"completed","role":"assistant","content":[{"type":"refusal","refusal":"no"}]},{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"brief"}],"encrypted_content":"opaque"},{"type":"function_call","id":"fc_1","call_id":"call_1","name":"lookup","arguments":"{\"q\":1}","status":"completed"}],"usage":{"input_tokens":3,"input_tokens_details":{"cached_tokens":0,"cache_write_tokens":0},"output_tokens":2,"output_tokens_details":{"reasoning_tokens":0},"total_tokens":5}}"#;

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
use codec::json::JsonView;
use codec::llm::text::component::{
    CitationDelta, CitationFormat, Collection, Content, IncompleteReason, ReasoningDetail,
    ReasoningDetailContent, ResponseChoice, ResponseError, ResponseMetadata, ResponseUsage,
    SSETextResponseComponent as Stream, TextDelta, TextResponseComponent as Text, ToolCallDelta,
    ToolType,
};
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

/// Encodes components for a Responses client.
fn encode_responses(components: &[Stream], write_size: usize, finish: bool) -> Vec<u8> {
    let mut encoder = OpenAIResponseSseEncoder::new();
    let mut wire = Vec::new();
    for component in components {
        write_component(
            &mut encoder,
            Some(&mut component.clone()),
            write_size,
            &mut wire,
        );
    }
    if finish {
        write_component::<Stream>(&mut encoder, None, write_size, &mut wire);
        <_ as Encoder<Stream>>::finish(encoder).unwrap();
    }
    wire
}

fn response_metadata() -> ResponseMetadata {
    ResponseMetadata {
        id: "resp_1".into(),
        created: Some(1),
        model: "demo".into(),
        ..Default::default()
    }
}

fn response_delta(output: TextDelta, logprobs: Option<&str>) -> Stream {
    Stream::Delta {
        metadata: response_metadata(),
        choices: Collection::Single(ResponseChoice {
            index: 0,
            output,
            finish_reason: None,
            native_finish_reason: None,
            logprobs: logprobs.map(|source| JsonView::try_from(source.to_owned()).unwrap()),
        }),
        usage: None,
    }
}

fn response_end(incomplete: Option<IncompleteReason>) -> Stream {
    Stream::Completed {
        metadata: ResponseMetadata {
            incomplete,
            ..response_metadata()
        },
        usage: Some(ResponseUsage {
            prompt_tokens: 3,
            completion_tokens: 2,
            total_tokens: 5,
            cost: None,
            is_byok: None,
            prompt_tokens_details: None,
            completion_tokens_details: None,
            timing: None,
            cost_details: None,
        }),
    }
}

#[test]
fn responses_sse_lifecycle_reaches_client_through_raw_forwarding() {
    let start = [
        Stream::Metadata(response_metadata()),
        response_delta(
            TextDelta {
                content: Some(Content::Text("partial".into())),
                ..Default::default()
            },
            None,
        ),
    ];
    let failed = Stream::Error {
        metadata: response_metadata(),
        choices: Collection::Owned(Vec::new()),
        usage: None,
        error: ResponseError {
            code: 500,
            message: String::from("busy"),
            metadata: None,
        },
    };

    for (read_size, write_size) in WINDOWS {
        assert!(matches!(
            forward_responses(
                &encode_responses(&start, write_size, false),
                (read_size, write_size)
            ),
            Err(OpenAIResponseSseDecodeError::IncompleteStream)
        ));
        for last in [
            response_end(None),
            response_end(Some(IncompleteReason::OutputLimit)),
            failed.clone(),
        ] {
            let components = [&start[..], std::slice::from_ref(&last)].concat();
            let source = encode_responses(&components, write_size, true);
            let wire = forward_responses(&source, (read_size, write_size)).unwrap();
            assert_eq!(wire, source);

            let components = events::<OpenAIResponseSseDecoder>(&wire, 7).unwrap();
            let [Stream::Metadata(metadata), delta, terminal] = components.as_slice() else {
                panic!("unexpected client components: {components:?}");
            };
            assert_eq!(metadata.id, "resp_1");
            assert!(matches!(delta.choices(), Some(Collection::Single(choice))
                if matches!(&choice.output.content, Some(Content::Text(text)) if text == "partial")));
            if last.error().is_some() {
                assert_eq!(terminal.error().unwrap().message, "busy");
                continue;
            }
            assert!(matches!(terminal, Stream::Completed { .. }));
            assert_eq!(terminal.metadata().incomplete, last.metadata().incomplete);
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

#[test]
fn responses_sse_round_trips_annotations_refusal_reasoning_and_tool_calls() {
    let reasoning = |content, index| TextDelta {
        reasoning_details: Some(Collection::Single(ReasoningDetail {
            content,
            id: Some("rs_1".into()),
            format: Some("openai-responses-v1".into()),
            index,
        })),
        ..Default::default()
    };
    let call = |index, id: Option<&str>, name: Option<&str>, arguments: Option<&str>| TextDelta {
        tool_calls: Some(Collection::Single(ToolCallDelta {
            index,
            id: id.map(str::to_owned),
            kind: id.map(|_| ToolType::Function),
            name: name.map(str::to_owned),
            arguments: arguments.map(str::to_owned),
        })),
        ..Default::default()
    };
    let citation =
        r#"{"type":"file_citation","file_id":"file_1","filename":"source.txt","index":0}"#;
    let components = [
        Stream::Metadata(response_metadata()),
        response_delta(
            TextDelta {
                content: Some(Content::Text("partial".into())),
                content_index: Some(0),
                ..Default::default()
            },
            Some(r#"[{"token":"partial","logprob":-0.5}]"#),
        ),
        response_delta(
            TextDelta {
                content_index: Some(0),
                citation: Some(CitationDelta {
                    format: CitationFormat::OpenAIResponses,
                    index: Some(0),
                    value: JsonView::try_from(citation.to_owned()).unwrap(),
                }),
                ..Default::default()
            },
            None,
        ),
        response_delta(
            TextDelta {
                refusal: Some("no".into()),
                ..Default::default()
            },
            None,
        ),
        response_delta(
            reasoning(
                ReasoningDetailContent::Summary {
                    summary: "brief".into(),
                },
                Some(0),
            ),
            None,
        ),
        response_delta(
            reasoning(
                ReasoningDetailContent::Encrypted {
                    data: "opaque".into(),
                },
                None,
            ),
            None,
        ),
        response_delta(call(0, Some("call_1"), Some("lookup"), None), None),
        response_delta(call(0, None, None, Some(r#"{"q":"#)), None),
        response_delta(call(0, None, None, Some("1}")), None),
        response_delta(call(1, Some("call_2"), Some("lookup"), None), None),
        response_delta(call(1, None, None, Some("{}")), None),
        response_end(Some(IncompleteReason::OutputLimit)),
    ];

    for (read_size, write_size) in WINDOWS {
        let source = encode_responses(&components, write_size, true);
        let events = events::<OpenAIResponseSseDecoder>(&source, read_size).unwrap();
        let (last, deltas) = events.split_last().unwrap();
        assert_eq!(deltas, &components[..components.len() - 1]);
        assert_eq!(last.usage().unwrap().total_tokens, 5);
        assert!(matches!(last, Stream::Completed { .. }));
        assert_eq!(
            forward_responses(&source, (read_size, write_size)).unwrap(),
            source
        );
    }
}

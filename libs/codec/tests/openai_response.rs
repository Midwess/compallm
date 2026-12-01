#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::openai_response::request::{
    OpenAIResponseRequestDecoder, OpenAIResponseRequestEncoder,
};

#[test]
fn request_round_trip() {
    let body = br#"{"model":"model","input":[{"role":"system","content":"Answer briefly."},{"role":"user","content":"Say hello."},{"role":"assistant","content":"Hello!"}]}"#;
    request_profile::round_trip(
        "openai_response",
        body,
        OpenAIResponseRequestDecoder::new(JsonDecoder::new()),
        OpenAIResponseRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
    );
}

#[path = "support/response.rs"]
mod response;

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

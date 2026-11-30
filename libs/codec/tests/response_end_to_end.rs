use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderError, EncoderStatus};
use codec::llm::text::component::{
    Collection, Content, IncompleteReason, ResponseError, SSETextResponseComponent as Stream,
    TextResponseComponent as Text,
};
use codec::llm::text::protocol::{anthropic, copenai, openai_completion, openai_response};
use serde_json::Value;
use std::fmt::Debug;
use std::io::Read;

use anthropic::response::{sse::*, text::*};
use copenai::response::{sse::*, text::*};
use openai_completion::response::{
    sse::{OpenAICompletionSseResponseDecoder, OpenAICompletionSseResponseEncoder},
    text::{OpenAICompletionTextResponseDecoder, OpenAICompletionTextResponseEncoder},
};
use openai_response::response::{sse::*, text::*};

const WINDOWS: [(usize, usize); 3] = [(1, 1), (17, 11), (4096, 4096)];

fn decode<D: Decoder + 'static>(
    mut decoder: D,
    mut source: &[u8],
    read_size: usize,
    mut on_component: impl for<'a> FnMut(D::Component<'a>),
) -> Result<(), D::Error> {
    let mut buffer = [0; 4096];
    'read: loop {
        let count = source.read(&mut buffer[..read_size]).unwrap();
        let mut input = &buffer[..count];
        loop {
            match decoder.next(&mut input, count == 0)? {
                DecoderStatus::Component(component) => on_component(component),
                DecoderStatus::NeedInput => {
                    assert!(input.is_empty() && count != 0);
                    break;
                }
                DecoderStatus::Finished => {
                    assert!(input.is_empty() && source.is_empty());
                    break 'read;
                }
            }
        }
    }
    decoder.finish()
}

fn write_component<C>(
    encoder: &mut impl Encoder<C, Error = EncoderError>,
    mut component: Option<&mut C>,
    write_size: usize,
    wire: &mut Vec<u8>,
) {
    let mut buffer = [0; 4096];
    loop {
        match encoder
            .next(component.as_deref_mut(), &mut buffer[..write_size])
            .unwrap()
        {
            EncoderStatus::NeedOutput { written } => {
                assert!(written > 0);
                wire.extend_from_slice(&buffer[..written]);
            }
            EncoderStatus::ComponentFinished { written } if component.is_some() => {
                wire.extend_from_slice(&buffer[..written]);
                return;
            }
            EncoderStatus::Finished { written } if component.is_none() => {
                wire.extend_from_slice(&buffer[..written]);
                return;
            }
            status => panic!("unexpected encoder status: {status:?}"),
        }
    }
}

fn transcode<D, E>(source: &[u8], (read_size, write_size): (usize, usize)) -> Vec<u8>
where
    D: Decoder + Default + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<D::Component<'a>, Error = EncoderError> + Default,
{
    let mut wire = Vec::new();
    let mut encoder = E::default();
    decode(D::default(), source, read_size, |mut component| {
        write_component(&mut encoder, Some(&mut component), write_size, &mut wire);
    })
    .unwrap();
    write_component(&mut encoder, None, write_size, &mut wire);
    encoder.finish().unwrap();
    wire
}

const CHAT_JSON: &[u8] = br#"{"object":"chat.completion","id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"message":{"role":"assistant","content":"caf\u00e9\n"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;
const COMPAT_JSON: &[u8] = br#"{"object":"chat.completion","id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"message":{"role":"assistant","content":"caf\u00e9\n","reasoning_details":[{"type":"reasoning.summary","summary":"brief"}]},"finish_reason":"stop"},{"index":1,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;
const ANTHROPIC_JSON: &[u8] = br#"{"type":"message","id":"msg_1","model":"demo","role":"assistant","content":[{"type":"thinking","thinking":"brief","signature":"sig"},{"type":"redacted_thinking","data":"opaque"},{"type":"text","text":"source","citations":[{"type":"char_location","cited_text":"source","document_index":0,"start_char_index":0,"end_char_index":6}]},{"type":"tool_use","id":"toolu_1","name":"lookup","input":{"q":1}}],"stop_reason":"tool_use","stop_sequence":null,"usage":{"input_tokens":3,"output_tokens":2}}"#;
const RESPONSES_JSON: &[u8] = br#"{"object":"response","id":"resp_1","created_at":1,"model":"demo","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","id":"msg_1","status":"incomplete","role":"assistant","content":[{"type":"output_text","text":"partial","annotations":[{"type":"file_citation","file_id":"file_1","filename":"source.txt","index":0}],"logprobs":[{"token":"partial","logprob":-0.5}]}]},{"type":"message","id":"msg_2","status":"completed","role":"assistant","content":[{"type":"refusal","refusal":"no"}]},{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"brief"}],"encrypted_content":"opaque"},{"type":"function_call","id":"fc_1","call_id":"call_1","name":"lookup","arguments":"{\"q\":1}","status":"completed"}],"usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}}"#;

const CHAT_ERROR: &[u8] = br#"{"error":{"code":429,"message":"busy"}}"#;
const ANTHROPIC_ERROR: &[u8] =
    br#"{"type":"error","error":{"type":"rate_limit_error","message":"busy"}}"#;
const RESPONSES_ERROR: &[u8] = br#"{"error":{"code":"rate_limit_exceeded","message":"busy"}}"#;

fn json_roundtrip<D, E>(body: &[u8], error: &[u8])
where
    D: for<'a> Decoder<Component<'a> = Text<&'a str>> + Default + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<Text<&'a str>, Error = EncoderError> + Default,
{
    for source in [body, error] {
        let expected: Value = serde_json::from_slice(source).unwrap();
        for window in WINDOWS {
            let wire = transcode::<D, E>(source, window);
            let actual: Value = serde_json::from_slice(&wire).unwrap();
            assert_eq!(actual, expected, "windows: {window:?}");
            decode(D::default(), &wire, 7, |_| {}).unwrap();
        }
        assert!(decode(D::default(), &source[..source.len() - 1], 7, |_| {}).is_err());
    }
}

#[test]
fn json_responses_roundtrip_with_fragmented_transport() {
    json_roundtrip::<CompatibleOpenAITextResponseDecoder, CompatibleOpenAITextResponseEncoder>(
        COMPAT_JSON,
        CHAT_ERROR,
    );
    json_roundtrip::<OpenAICompletionTextResponseDecoder, OpenAICompletionTextResponseEncoder>(
        CHAT_JSON, CHAT_ERROR,
    );
    json_roundtrip::<AnthropicTextResponseDecoder, AnthropicTextResponseEncoder>(
        ANTHROPIC_JSON,
        ANTHROPIC_ERROR,
    );
    json_roundtrip::<OpenAIResponseTextDecoder, OpenAIResponseTextEncoder>(
        RESPONSES_JSON,
        RESPONSES_ERROR,
    );
}

const CHAT_SSE: &str = concat!(
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant","content":"caf"#,
    "\u{e9}",
    r#"\n"}}]}"#,
    "\n\n",
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
    "\n\n",
    r#"data: {"id":"chat_1","created":1,"model":"demo","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#,
    "\n\n",
);
const COMPAT_SSE: &str = concat!(
    r#"data: {"id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":"}}],"reasoning_details":[{"type":"reasoning.summary","summary":"brief"}]}}]}"#,
    "\n\n",
    r#"data: {"id":"gen_1","created":1,"model":"demo","provider":"example","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#,
    "\n\n",
);
const CHAT_SSE_ERROR: &str = "data: {\"id\":\"chat_1\",\"created\":1,\"model\":\"demo\",\"choices\":[],\"error\":{\"code\":429,\"message\":\"busy\"}}\n\n";
const CHAT_STOP: &str = "data: [DONE]\n\n";

const ANTHROPIC_START: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"model\":\"demo\",\"content\":[],\"usage\":{\"input_tokens\":3}}}\n\n";
const ANTHROPIC_SSE: &str = concat!(
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"caf"#,
    "\u{e9}",
    r#"\n"}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"citations_delta","citation":{"type":"char_location","document_index":0,"start_char_index":0,"end_char_index":4,"cited_text":"caf\u00e9"}}}"#,
    "\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
);
const ANTHROPIC_STOP: &str = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
const ANTHROPIC_SSE_ERROR: &str = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n";

fn events<D>(source: &[u8], read_size: usize) -> Result<Vec<Stream>, D::Error>
where
    D: for<'a> Decoder<Component<'a> = Stream<&'a str>> + Default + 'static,
{
    let mut events = Vec::new();
    decode(D::default(), source, read_size, |component| {
        events.push(component.into_owned());
    })?;
    Ok(events)
}

fn sse_roundtrip<D, E>(prefix: &str, stop: &str, error: &str, error_code: u32)
where
    D: for<'a> Decoder<Component<'a> = Stream<&'a str>> + Default + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<Stream<&'a str>, Error = EncoderError> + Default,
{
    assert!(events::<D>(prefix.as_bytes(), 7).is_err());
    for (source, expected_error) in [
        (format!("{prefix}{stop}"), None),
        (error.into(), Some(error_code)),
    ] {
        let expected = events::<D>(source.as_bytes(), 7).unwrap();
        assert_eq!(
            expected.last().unwrap().error().map(|error| error.code),
            expected_error
        );
        if expected_error.is_none() {
            assert_eq!(expected.last().unwrap().usage().unwrap().total_tokens, 5);
        }
        for window in WINDOWS {
            let wire = transcode::<D, E>(source.as_bytes(), window);
            let actual = events::<D>(&wire, 7).unwrap();
            assert_eq!(actual, expected, "windows: {window:?}");
        }
    }
}

#[test]
fn chat_and_anthropic_sse_roundtrip_with_fragmented_transport() {
    sse_roundtrip::<CompatibleOpenAISseResponseDecoder, CompatibleOpenAISseResponseEncoder>(
        COMPAT_SSE,
        CHAT_STOP,
        CHAT_SSE_ERROR,
        429,
    );
    sse_roundtrip::<OpenAICompletionSseResponseDecoder, OpenAICompletionSseResponseEncoder>(
        CHAT_SSE,
        CHAT_STOP,
        CHAT_SSE_ERROR,
        429,
    );
    sse_roundtrip::<AnthropicSseResponseDecoder, AnthropicSseResponseEncoder>(
        &format!("{ANTHROPIC_START}{ANTHROPIC_SSE}"),
        ANTHROPIC_STOP,
        &format!("{ANTHROPIC_START}{ANTHROPIC_SSE_ERROR}"),
        529,
    );
}

#[test]
fn chat_text_and_usage_reach_an_anthropic_sse_client() {
    let source = format!("{CHAT_SSE}{CHAT_STOP}");
    for window in WINDOWS {
        let wire = transcode::<OpenAICompletionSseResponseDecoder, AnthropicSseResponseEncoder>(
            source.as_bytes(),
            window,
        );
        let components = events::<AnthropicSseResponseDecoder>(&wire, 7).unwrap();
        let mut text = String::new();
        let mut stop = None;
        for choice in components.iter().filter_map(|chunk| chunk.choices()) {
            let Collection::Single(choice) = choice else {
                panic!("expected one Anthropic choice");
            };
            if let Some(Content::Text(piece)) = &choice.output.content {
                text.push_str(piece);
            }
            if choice.finish_reason.is_some() {
                stop = choice.native_finish_reason.as_deref();
            }
        }
        assert_eq!(text, "caf\u{e9}\n");
        assert_eq!(stop, Some("end_turn"));
        assert_eq!(components.last().unwrap().usage().unwrap().total_tokens, 5);
    }
}

fn forward_responses(
    mut source: &[u8],
    (read_size, write_size): (usize, usize),
) -> Result<Vec<u8>, OpenAIResponseSseDecodeError> {
    let mut decoder = OpenAIResponseSseDecoder::new();
    let mut wire = Vec::new();
    let mut output = [0; 4096];
    let mut buffer = [0; 4096];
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

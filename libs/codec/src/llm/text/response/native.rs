//! Reads what the gateway needs from a response that the client receives unchanged.

use super::sse::decoder::{SseFrameError, SseFramer};
use crate::decoder::DecoderError;
use crate::json::{JsonContainer, JsonDecoder, JsonView};
use crate::llm::text::component::ResponseUsage;
use crate::llm::text::protocol::{
    anthropic::response::AnthropicUsage, copenai::response::ChatUsage,
    gemini::response::GeminiUsage, openai_response::response::ResponsesUsage,
};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeProtocol {
    ChatCompletions,
    Responses,
    Messages,
    Gemini,
}

/// How far a response has come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativePhase {
    #[default]
    Open,
    Finished,
    /// The provider ran the request but could not complete it.
    Failed,
    /// The provider sent an error in place of a response.
    Error,
}

#[derive(Debug)]
pub struct NativeEvent<'a> {
    pub usage: Option<ResponseUsage>,
    pub phase: NativePhase,
    /// The event data around its usage, or `None` when it holds nothing else.
    pub without_usage: Option<[&'a [u8]; 2]>,
}

enum Counts {
    Chat,
    Responses,
    // Anthropic spreads the counts over two events.
    Messages(AnthropicUsage),
    // Gemini can report grounding before usage.
    Gemini { grounded: bool },
}

/// Observes one response without changing it.
pub struct NativeResponse {
    counts: Counts,
    framer: SseFramer,
    event: Vec<u8>,
    json: JsonContainer,
    finished: bool,
}

impl NativeResponse {
    pub fn new(protocol: NativeProtocol) -> Self {
        Self {
            counts: match protocol {
                NativeProtocol::ChatCompletions => Counts::Chat,
                NativeProtocol::Responses => Counts::Responses,
                NativeProtocol::Messages => Counts::Messages(AnthropicUsage::default()),
                NativeProtocol::Gemini => Counts::Gemini { grounded: false },
            },
            framer: SseFramer::default(),
            event: Vec::new(),
            json: JsonContainer::new(JsonDecoder::new()),
            finished: false,
        }
    }

    /// Reads a complete JSON response.
    pub fn read_document<'a>(&mut self, body: &'a [u8]) -> Result<NativeEvent<'a>, DecoderError> {
        self.counts
            .read(&mut self.json, body)
            .ok_or(DecoderError::InvalidInput("invalid JSON response"))
    }

    /// Reads the next server-sent event, or returns `None` when the input runs out.
    pub fn next_event<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
    ) -> Result<Option<NativeEvent<'a>>, DecoderError> {
        let Self {
            counts,
            framer,
            event,
            json,
            finished,
        } = self;
        if framer.at_event_boundary() {
            event.clear();
        }
        let frame = framer
            .advance_fragmented(input, true, |bytes| {
                event.extend_from_slice(bytes);
                Ok(())
            })
            .map_err(|error| match error {
                SseFrameError::EventTooLarge => DecoderError::LimitExceeded("SSE header"),
                SseFrameError::Json(error) => error.into(),
                SseFrameError::InvalidProjection => DecoderError::InvalidState,
            })?;
        let Some(frame) = frame else {
            return Ok(None);
        };
        let data = if frame.streamed() {
            event.as_slice()
        } else {
            framer.current(&frame).data
        };
        let read = counts.read(json, data).unwrap_or(NativeEvent {
            usage: None,
            phase: if data.trim_ascii() == b"[DONE]" {
                NativePhase::Finished
            } else {
                NativePhase::Open
            },
            without_usage: Some([data, &[]]),
        });
        *finished |= read.phase != NativePhase::Open;
        Ok(Some(read))
    }

    /// Reports whether the stream has reached its end.
    pub fn finished(&self) -> bool {
        self.finished
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
enum EventKind {
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "message_stop")]
    MessageStop,
    #[serde(rename = "response.completed")]
    ResponseCompleted,
    #[serde(rename = "response.incomplete")]
    ResponseIncomplete,
    #[serde(rename = "response.failed")]
    ResponseFailed,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Chat<'a> {
    #[serde(default)]
    choices: Option<Vec<Choice<'a>>>,
    #[serde(borrow)]
    usage: Option<&'a RawValue>,
    #[serde(borrow)]
    error: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Choice<'a> {
    #[serde(borrow)]
    finish_reason: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Messages<'a> {
    #[serde(rename = "type")]
    kind: Option<EventKind>,
    #[serde(borrow)]
    usage: Option<&'a RawValue>,
    #[serde(borrow)]
    message: Option<Nested<'a>>,
}

#[derive(Deserialize)]
struct Responses<'a> {
    #[serde(rename = "type")]
    kind: Option<EventKind>,
    #[serde(borrow)]
    status: Option<&'a RawValue>,
    #[serde(borrow)]
    usage: Option<&'a RawValue>,
    #[serde(borrow)]
    error: Option<&'a RawValue>,
    #[serde(borrow)]
    response: Option<Nested<'a>>,
}

#[derive(Deserialize)]
struct Nested<'a> {
    #[serde(borrow)]
    usage: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gemini<'a> {
    #[serde(default, borrow)]
    candidates: Option<Vec<GeminiCandidate<'a>>>,
    #[serde(borrow)]
    usage_metadata: Option<&'a RawValue>,
    #[serde(borrow)]
    prompt_feedback: Option<&'a RawValue>,
    #[serde(borrow)]
    error: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiCandidate<'a> {
    #[serde(borrow)]
    finish_reason: Option<&'a RawValue>,
    #[serde(borrow)]
    grounding_metadata: Option<&'a RawValue>,
}

impl Counts {
    /// Returns `None` for data that is not a JSON object of this protocol.
    fn read<'a>(&mut self, json: &mut JsonContainer, data: &'a [u8]) -> Option<NativeEvent<'a>> {
        // Counts that do not match the protocol leave the usage unknown, not the response broken.
        let mut without_usage = Some([data, &[][..]]);
        let (usage, phase) = match self {
            Self::Chat => {
                let event: Chat<'_> = serde_json::from_slice(data).ok()?;
                let choices = event.choices.unwrap_or_default();
                let phase = if event.error.is_some() {
                    NativePhase::Error
                } else if choices.iter().any(|choice| choice.finish_reason.is_some()) {
                    NativePhase::Finished
                } else {
                    NativePhase::Open
                };
                if let Some(usage) = event.usage {
                    without_usage = if choices.is_empty() && event.error.is_none() {
                        None
                    } else {
                        Some(around_member(data, usage.get()))
                    };
                }
                let usage = event.usage.and_then(|usage| {
                    json.deserialize_document::<ChatUsage<'_>>(usage.get().as_bytes())
                        .ok()
                        .map(|usage| ResponseUsage::from(usage).into_owned())
                });
                (usage, phase)
            }
            Self::Responses => {
                let event: Responses<'_> = serde_json::from_slice(data).ok()?;
                let phase = match event.kind {
                    Some(EventKind::Error) => NativePhase::Error,
                    Some(EventKind::ResponseFailed) => NativePhase::Failed,
                    Some(EventKind::ResponseCompleted | EventKind::ResponseIncomplete) => {
                        NativePhase::Finished
                    }
                    _ if event
                        .status
                        .is_some_and(|value| value.get() == "\"failed\"") =>
                    {
                        NativePhase::Failed
                    }
                    _ if event.error.is_some() => NativePhase::Error,
                    _ => NativePhase::Open,
                };
                let usage = event
                    .usage
                    .or_else(|| event.response.and_then(|response| response.usage))
                    .and_then(|usage| {
                        json.deserialize_document::<ResponsesUsage<'_>>(usage.get().as_bytes())
                            .ok()
                            .map(|usage| ResponseUsage::from(usage).into_owned())
                    });
                (usage, phase)
            }
            Self::Messages(counts) => {
                let event: Messages<'_> = serde_json::from_slice(data).ok()?;
                let phase = match event.kind {
                    Some(EventKind::Error) => NativePhase::Error,
                    Some(EventKind::MessageStop) => NativePhase::Finished,
                    _ => NativePhase::Open,
                };
                let usage = event
                    .usage
                    .or_else(|| event.message.and_then(|message| message.usage))
                    .and_then(|usage| serde_json::from_str::<AnthropicUsage>(usage.get()).ok())
                    .and_then(|usage| {
                        counts.update(usage);
                        ResponseUsage::try_from(*counts).ok()
                    })
                    .map(ResponseUsage::into_owned);
                (usage, phase)
            }
            Self::Gemini { grounded } => {
                let event: Gemini<'_> = serde_json::from_slice(data).ok()?;
                let candidates = event.candidates.unwrap_or_default();
                *grounded |= candidates
                    .iter()
                    .filter_map(|candidate| candidate.grounding_metadata)
                    .any(|metadata| {
                        JsonView::parse_object(metadata.get())
                            .is_some_and(GeminiUsage::is_billable_grounding)
                    });
                let phase = if event.error.is_some() {
                    NativePhase::Error
                } else if event.prompt_feedback.is_some()
                    || candidates
                        .iter()
                        .any(|candidate| candidate.finish_reason.is_some())
                {
                    NativePhase::Finished
                } else {
                    NativePhase::Open
                };
                let usage = event
                    .usage_metadata
                    .and_then(|usage| serde_json::from_str::<GeminiUsage>(usage.get()).ok())
                    .map(|usage| ResponseUsage::from((usage, *grounded)).into_owned());
                (usage, phase)
            }
        };
        Some(NativeEvent {
            usage,
            phase,
            without_usage,
        })
    }
}

/// Splits a JSON object around one of its members. `value` must borrow from `object`.
fn around_member<'a>(object: &'a [u8], value: &str) -> [&'a [u8]; 2] {
    let start = (value.as_ptr() as usize).saturating_sub(object.as_ptr() as usize);
    let (before, rest) = object.split_at(start.min(object.len()));
    let after = &rest[value.len().min(rest.len())..];
    // The key ends at the last quote before the value and holds no quote of its own.
    let key = before
        .iter()
        .rposition(|&byte| byte == b'"')
        .and_then(|end| before[..end].iter().rposition(|&byte| byte == b'"'))
        .unwrap_or(0);
    let before = before[..key].trim_ascii_end();
    match before.strip_suffix(b",") {
        Some(before) => [before, after],
        None => {
            let after = after.trim_ascii_start();
            [before, after.strip_prefix(b",").unwrap_or(after)]
        }
    }
}

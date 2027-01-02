use super::super::status::is_hosted_item;
use super::component::Event;
use super::streamed::StreamedParser;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::{
    CitationDelta, CitationFormat, Collection, Content, ReasoningDetail, ReasoningDetailContent,
    ResponseChoice, ResponseError, ResponseMetadata, SSETextResponseComponent, TextDelta,
    ToolCallDelta, ToolType,
};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::sse::decoder::{SseFrameError, SseFramer};
use compallm_serde_rules::borrowed::Text;

#[derive(Debug, thiserror::Error)]
pub enum OpenAIResponseSseDecodeError {
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
    #[error("SSE header line exceeds 8 MiB")]
    EventTooLarge,
    #[error("invalid Responses API event: {0}")]
    InvalidEvent(&'static str),
    #[error("Responses API stream ended before a terminal event")]
    IncompleteStream,
    #[error("invalid Responses API SSE decoder state")]
    InvalidState,
    #[error("Responses API provider error before response.created: {0}")]
    Provider(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Message,
    Function,
    Reasoning,
    Hosted,
}

impl ItemKind {
    fn parse(kind: &str) -> Option<Self> {
        match kind {
            "message" => Some(Self::Message),
            "function_call" => Some(Self::Function),
            "reasoning" => Some(Self::Reasoning),
            kind if is_hosted_item(kind) => Some(Self::Hosted),
            _ => None,
        }
    }
}

pub struct OpenAIResponseSseDecoder {
    sse: SseFramer,
    streamed: StreamedParser,
    id: String,
    model: String,
    created: Option<u64>,
    active: Option<ItemKind>,
    next_index: u32,
    /// The number of tool calls so far.
    calls: u32,
    /// The number of text parts in earlier items, and in the active one.
    first_part: u32,
    parts: u32,
    done: bool,
    decode_state: DecodeState,
}

impl Default for OpenAIResponseSseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAIResponseSseDecoder {
    pub fn new() -> Self {
        Self {
            sse: SseFramer::default(),
            streamed: StreamedParser::default(),
            id: String::with_capacity(4096),
            model: String::with_capacity(4096),
            created: None,
            active: None,
            next_index: 0,
            calls: 0,
            first_part: 0,
            parts: 0,
            done: false,
            decode_state: DecodeState::default(),
        }
    }

    /// Decode incrementally and copy the original bytes into caller-provided output.
    ///
    /// Use this for unchanged Responses-to-Responses forwarding, not with a
    /// re-encoded stream. Send only the returned byte count. If `NeedInput`
    /// leaves input unread, retry it with fresh output space before reading more.
    /// Keep calling through EOF, even after the terminal component: remaining
    /// bytes are forwarded without parsing. A later decode error cannot retract
    /// bytes already forwarded. Use a nonempty output slice to make progress.
    pub fn next_forwarded<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
        output: &mut [u8],
    ) -> Result<
        (DecoderStatus<<Self as Decoder>::Component<'a>>, usize),
        OpenAIResponseSseDecodeError,
    > {
        let (source, remaining) = input.split_at(input.len().min(output.len()));
        let eof = eof && remaining.is_empty();
        if self.done && !self.decode_state.failed() {
            output[..source.len()].copy_from_slice(source);
            *input = remaining;
            let status = if eof {
                DecoderStatus::Finished
            } else {
                DecoderStatus::NeedInput
            };
            return Ok((status, source.len()));
        }
        let mut window = source;
        let status = self.next(&mut window, eof)?;
        let written = source.len() - window.len();
        output[..written].copy_from_slice(&source[..written]);
        *input = &input[written..];
        Ok((status, written))
    }

    fn frame_error(error: SseFrameError) -> OpenAIResponseSseDecodeError {
        match error {
            SseFrameError::Json(error) => OpenAIResponseSseDecodeError::Json(error),
            SseFrameError::EventTooLarge => OpenAIResponseSseDecodeError::EventTooLarge,
            SseFrameError::InvalidProjection => {
                OpenAIResponseSseDecodeError::InvalidEvent("invalid streamed SSE event")
            }
        }
    }

    fn count_part(&mut self, index: Option<u32>) {
        if let Some(index) = index {
            self.parts = self.parts.max(index.saturating_add(1));
        }
    }

    /// The output items together are one reply, so they share a choice.
    fn choice(output: TextDelta<&str>) -> Collection<ResponseChoice<TextDelta<&str>, &str>, &str> {
        Collection::Single(ResponseChoice {
            index: 0,
            output,
            finish_reason: None,
            native_finish_reason: None,
            logprobs: None,
        })
    }
}

impl Decoder for OpenAIResponseSseDecoder {
    type Component<'a> = SSETextResponseComponent<&'a str>;
    type Error = OpenAIResponseSseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        self.decode_state.begin(Self::Error::InvalidState)?;
        loop {
            if self.done {
                self.decode_state.succeeded();
                return Ok(DecoderStatus::Finished);
            }
            let Some(frame) = self
                .sse
                .advance_fragmented(input, false, |fragment| self.streamed.push(fragment))
                .map_err(Self::frame_error)?
            else {
                if eof {
                    return Err(Self::Error::IncompleteStream);
                }
                self.decode_state.succeeded();
                return Ok(DecoderStatus::NeedInput);
            };
            self.streamed.seal().map_err(Self::frame_error)?;
            let event: Event<'_> = self.streamed.event()?;
            let name = self.sse.current(&frame).name;
            if name.is_some_and(|name| name != event.kind.as_bytes()) {
                return Err(Self::Error::InvalidEvent(
                    "event name does not match JSON type",
                ));
            }
            match event.kind {
                "response.created" if self.created.is_none() => {
                    let response = event
                        .response
                        .ok_or(Self::Error::InvalidEvent("missing response"))?;
                    if response.id.is_empty() || response.model.is_empty() {
                        return Err(Self::Error::InvalidEvent("missing response id or model"));
                    }
                    self.id.push_str(response.id);
                    self.model.push_str(response.model);
                    self.created = Some(response.created_at);
                    break;
                }
                "response.output_item.added"
                    if self.created.is_some()
                        && self.active.is_none()
                        && event.output_index == Some(self.next_index) =>
                {
                    let item = event
                        .item
                        .ok_or(Self::Error::InvalidEvent("missing output item"))?;
                    let kind = ItemKind::parse(item.kind)
                        .ok_or(Self::Error::InvalidEvent("unsupported output item"))?;
                    if kind == ItemKind::Function
                        && (item.id.as_ref().is_none_or(|Text(id)| id.is_empty())
                            || item.call_id.as_ref().is_none_or(|Text(id)| id.is_empty())
                            || item.name.as_ref().is_none_or(|Text(name)| name.is_empty()))
                    {
                        return Err(Self::Error::InvalidEvent(
                            "missing function item id, call id, or name",
                        ));
                    }
                    self.active = Some(kind);
                    if kind == ItemKind::Function {
                        self.calls += 1;
                        break;
                    }
                }
                "response.output_text.delta" | "response.refusal.delta"
                    if self.active == Some(ItemKind::Message)
                        && event.output_index == Some(self.next_index)
                        && event.delta.is_some() =>
                {
                    if event.logprobs.as_ref().is_some_and(|logprobs| {
                        !logprobs.0.items().is_some_and(|mut items| {
                            items.all(|item| item.as_ref().starts_with('{'))
                        })
                    }) {
                        return Err(Self::Error::InvalidEvent("expected logprob objects"));
                    }
                    self.count_part(event.content_index);
                    break;
                }
                "response.output_text.annotation.added"
                    if self.active == Some(ItemKind::Message)
                        && event.output_index == Some(self.next_index)
                        && event.content_index.is_some()
                        && event.annotation_index.is_some()
                        && event.annotation.is_some() =>
                {
                    self.count_part(event.content_index);
                    break;
                }
                "response.function_call_arguments.delta"
                    if self.active == Some(ItemKind::Function)
                        && event.output_index == Some(self.next_index)
                        && event.delta.is_some() =>
                {
                    break;
                }
                "response.reasoning_summary_text.delta"
                    if self.active == Some(ItemKind::Reasoning)
                        && event.output_index == Some(self.next_index)
                        && event.delta.is_some()
                        && event.summary_index.is_some() =>
                {
                    break;
                }
                "response.reasoning_text.delta"
                    if self.active == Some(ItemKind::Reasoning)
                        && event.output_index == Some(self.next_index)
                        && event.delta.is_some() =>
                {
                    break;
                }
                "response.output_item.done"
                    if self.active.is_some()
                        && event.output_index == Some(self.next_index)
                        && event
                            .item
                            .as_ref()
                            .and_then(|item| ItemKind::parse(item.kind))
                            == self.active =>
                {
                    let encrypted = event.item.is_some_and(|item| {
                        item.kind == "reasoning" && item.encrypted_content.is_some()
                    });
                    self.active = None;
                    self.first_part = self
                        .first_part
                        .saturating_add(std::mem::take(&mut self.parts));
                    self.next_index = self
                        .next_index
                        .checked_add(1)
                        .ok_or(Self::Error::InvalidEvent("output index overflow"))?;
                    if encrypted {
                        break;
                    }
                }
                "response.completed" | "response.failed" | "response.incomplete" => {
                    let response = event
                        .response
                        .ok_or(Self::Error::InvalidEvent("missing terminal response"))?;
                    if self.created.is_none()
                        || response.id != self.id
                        || response.created_at != self.created.unwrap_or_default()
                        || event.kind.strip_prefix("response.") != Some(response.status)
                        || (event.kind == "response.completed" && self.active.is_some())
                    {
                        return Err(Self::Error::InvalidEvent("invalid terminal response"));
                    }
                    self.done = true;
                    break;
                }
                "error" => {
                    let Text(message) = event
                        .message
                        .ok_or(Self::Error::InvalidEvent("missing error message"))?;
                    if self.created.is_none() {
                        return Err(Self::Error::Provider(message.to_owned()));
                    }
                    self.done = true;
                    break;
                }
                "response.in_progress"
                | "response.content_part.added"
                | "response.content_part.done"
                | "response.output_text.done"
                | "response.refusal.done" => {}
                "response.function_call_arguments.done"
                    if self.active == Some(ItemKind::Function)
                        && event.output_index == Some(self.next_index) => {}
                "response.reasoning_summary_part.added"
                | "response.reasoning_summary_part.done"
                | "response.reasoning_summary_text.done"
                    if self.active == Some(ItemKind::Reasoning)
                        && event.output_index == Some(self.next_index) => {}
                "response.created"
                | "response.output_item.added"
                | "response.output_item.done"
                | "response.output_text.delta"
                | "response.output_text.annotation.added"
                | "response.refusal.delta"
                | "response.function_call_arguments.delta"
                | "response.function_call_arguments.done"
                | "response.reasoning_text.delta"
                | "response.reasoning_summary_text.delta"
                | "response.reasoning_summary_text.done"
                | "response.reasoning_summary_part.added"
                | "response.reasoning_summary_part.done" => {
                    return Err(Self::Error::InvalidEvent("out-of-order event"));
                }
                // Hosted tools report progress with events that carry no output.
                _ => {}
            }
        }
        let event: Event<'_> = self.streamed.event()?;
        let mut usage = None;
        let mut error = None;
        let incomplete = (event.kind == "response.incomplete").then(|| {
            event
                .response
                .as_ref()
                .and_then(|response| response.incomplete_details.as_ref())
                .and_then(|details| details.reason.as_ref())
                .map(|Text(reason)| *reason)
                .into()
        });
        let choices = match event.kind {
            "response.output_text.delta" | "response.refusal.delta" => {
                let Text(value) = event.delta.ok_or(Self::Error::InvalidState)?;
                let output = if event.kind == "response.output_text.delta" {
                    TextDelta {
                        content: Some(Content::Text(value)),
                        content_index: event
                            .content_index
                            .map(|index| self.first_part.saturating_add(index)),
                        ..TextDelta::default()
                    }
                } else {
                    TextDelta {
                        refusal: Some(value),
                        ..TextDelta::default()
                    }
                };
                Collection::Single(ResponseChoice {
                    index: 0,
                    output,
                    finish_reason: None,
                    native_finish_reason: None,
                    logprobs: event.logprobs.map(|value| value.0).filter(|value| {
                        value
                            .items()
                            .is_some_and(|mut entries| entries.next().is_some())
                    }),
                })
            }
            "response.output_text.annotation.added" => Self::choice(TextDelta {
                content_index: event
                    .content_index
                    .map(|index| self.first_part.saturating_add(index)),
                citation: event.annotation.map(|annotation| CitationDelta {
                    format: CitationFormat::OpenAIResponses,
                    index: event.annotation_index,
                    value: annotation.0,
                }),
                ..TextDelta::default()
            }),
            "response.output_item.added" | "response.function_call_arguments.delta" => {
                let index = self.calls.saturating_sub(1);
                let call = if let Some(item) = event.item {
                    ToolCallDelta {
                        index,
                        id: item.call_id.map(|Text(value)| value),
                        name: item.name.map(|Text(value)| value),
                        kind: Some(ToolType::Function),
                        arguments: item
                            .arguments
                            .map(|Text(value)| value)
                            .filter(|value| !value.is_empty()),
                    }
                } else {
                    ToolCallDelta {
                        index,
                        id: None,
                        name: None,
                        kind: None,
                        arguments: event.delta.map(|Text(value)| value),
                    }
                };
                Self::choice(TextDelta {
                    tool_calls: Some(Collection::Single(call)),
                    ..TextDelta::default()
                })
            }
            "response.reasoning_text.delta"
            | "response.reasoning_summary_text.delta"
            | "response.output_item.done" => {
                let (id, content) = if let Some(item) = event.item {
                    let Text(data) = item.encrypted_content.ok_or(Self::Error::InvalidState)?;
                    (item.id, ReasoningDetailContent::Encrypted { data })
                } else {
                    let Text(text) = event.delta.ok_or(Self::Error::InvalidState)?;
                    (
                        event.item_id,
                        if event.kind == "response.reasoning_text.delta" {
                            ReasoningDetailContent::Text {
                                text,
                                signature: None,
                            }
                        } else {
                            ReasoningDetailContent::Summary { summary: text }
                        },
                    )
                };
                Self::choice(TextDelta {
                    reasoning_details: Some(Collection::Single(ReasoningDetail {
                        id: id.map(|Text(value)| value),
                        format: Some("openai-responses-v1"),
                        index: event.summary_index,
                        content,
                    })),
                    ..TextDelta::default()
                })
            }
            _ => {
                let response = event.response;
                if event.kind != "response.created" {
                    usage = response.and_then(|value| {
                        if event.kind == "response.failed" {
                            error = Some(ResponseError {
                                code: 500,
                                message: value
                                    .error
                                    .map_or("Responses API did not complete", |error| {
                                        error.message
                                    }),
                                metadata: None,
                            });
                        }
                        value.usage.map(Into::into)
                    });
                }
                if let Some(Text(message)) = event.message.filter(|_| event.kind == "error") {
                    error = Some(ResponseError {
                        code: 500,
                        message,
                        metadata: None,
                    });
                }
                Collection::Owned(Vec::new())
            }
        };
        self.decode_state.succeeded();
        let metadata = ResponseMetadata {
            incomplete,
            id: &self.id,
            model: &self.model,
            created: self.created,
            provider: None,
            service_tier: None,
            system_fingerprint: None,
        };
        if matches!(event.kind, "response.completed" | "response.incomplete") {
            return Ok(DecoderStatus::Component(
                SSETextResponseComponent::Completed { metadata, usage },
            ));
        }
        Ok(DecoderStatus::Component(
            SSETextResponseComponent::from_chunk(metadata, choices, usage, error),
        ))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.decode_state.finish(
            self.done,
            Self::Error::InvalidState,
            Self::Error::IncompleteStream,
        )
    }
}

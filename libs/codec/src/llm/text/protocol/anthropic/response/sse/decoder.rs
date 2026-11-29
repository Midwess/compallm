use super::super::wire::{StopReason, Usage};
use super::component::Event;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::{
    CitationDelta, CitationFormat, Collection, Content, ReasoningDetail, ReasoningDetailContent,
    ResponseChoice, ResponseMetadata, Role, SSETextResponseComponent, TextDelta, ToolCallDelta,
    ToolType,
};
use crate::llm::text::response::sse::{
    decoder::{SseFrameError, SseFramer},
    json::{
        EventJson,
        Rule::{self, Object, Value},
    },
};
use compallm_serde_rules::borrowed::Text;
use std::cell::Cell;

#[derive(Debug, thiserror::Error)]
pub enum AnthropicSseResponseDecodeError {
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
    #[error("SSE header line exceeds 8 MiB")]
    EventTooLarge,
    #[error("invalid Anthropic stream: {0}")]
    InvalidEvent(&'static str),
    #[error("unsupported Anthropic content block or delta")]
    UnsupportedContent,
    #[error("Anthropic stream error before message_start ({code}): {message}")]
    Provider { code: u32, message: String },
    #[error("Anthropic stream ended before message_stop")]
    IncompleteStream,
    #[error("invalid Anthropic SSE decoder state")]
    InvalidState,
}

#[derive(Clone, Copy)]
enum BlockKind {
    Text,
    Tool,
    Thinking { signed: bool },
    Redacted,
}

struct State {
    id: String,
    model: String,
    usage: Usage,
    block: Option<u32>,
    block_kind: BlockKind,
    next_index: u32,
    started: bool,
    stopping: bool,
    done: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            id: String::with_capacity(4096),
            model: String::with_capacity(4096),
            usage: Usage::default(),
            block: None,
            block_kind: BlockKind::Text,
            next_index: 0,
            started: false,
            stopping: false,
            done: false,
        }
    }
}

const RULES: &[Rule] = &[
    Value("type"),
    Value("index"),
    Value("usage"),
    Object("error", &[Value("type"), Value("message")]),
    Object(
        "message",
        &[
            Value("id"),
            Value("model"),
            Value("role"),
            Value("type"),
            Value("content"),
            Value("usage"),
        ],
    ),
    Object(
        "content_block",
        &[
            Value("type"),
            Value("text"),
            Value("citations"),
            Value("id"),
            Value("name"),
            Value("input"),
            Value("thinking"),
            Value("signature"),
            Value("data"),
        ],
    ),
    Object(
        "delta",
        &[
            Value("type"),
            Value("text"),
            Value("citation"),
            Value("partial_json"),
            Value("thinking"),
            Value("signature"),
            Value("stop_reason"),
        ],
    ),
];

pub struct AnthropicSseResponseDecoder {
    sse: SseFramer,
    json: EventJson,
    state: State,
    failed: Cell<bool>,
}

impl Default for AnthropicSseResponseDecoder {
    fn default() -> Self {
        Self {
            sse: SseFramer::default(),
            json: EventJson::new(RULES),
            state: State::default(),
            failed: Cell::new(false),
        }
    }
}

impl AnthropicSseResponseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Decoder for AnthropicSseResponseDecoder {
    type Component<'a> = SSETextResponseComponent<&'a str>;
    type Error = AnthropicSseResponseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        if self.failed.replace(true) {
            return Err(Self::Error::InvalidState);
        }
        let frame = loop {
            if self.state.done {
                self.failed.set(false);
                return Ok(DecoderStatus::Finished);
            }
            let Some(frame) = self
                .sse
                .advance_fragmented(input, true, |bytes| Ok(self.json.push(bytes)?))
                .map_err(|error| match error {
                    SseFrameError::EventTooLarge => Self::Error::EventTooLarge,
                    SseFrameError::Json(error) => Self::Error::Json(error),
                    SseFrameError::InvalidProjection => Self::Error::InvalidState,
                })?
            else {
                if eof {
                    return Err(Self::Error::IncompleteStream);
                }
                self.failed.set(false);
                return Ok(DecoderStatus::NeedInput);
            };
            let source = (!frame.streamed()).then(|| self.sse.current(&frame).data);
            if let Some(source) = source {
                self.json.prepare(source)?;
            } else {
                self.json.seal()?;
            }
            let event: Event<'_> = self.json.deserialize(source)?;
            let name = self.sse.current(&frame).name;
            if name != Some(event.kind.as_bytes()) {
                return Err(Self::Error::InvalidEvent(
                    "event name does not match JSON type",
                ));
            }
            if self.state.accept(event)? {
                break frame;
            }
        };
        let source = (!frame.streamed()).then(|| self.sse.current(&frame).data);
        let event: Event<'_> = self.json.deserialize(source)?;
        let component = self.state.component(event)?;
        self.failed.set(false);
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed.get() {
            Err(Self::Error::InvalidState)
        } else if !self.state.done {
            Err(Self::Error::IncompleteStream)
        } else {
            Ok(())
        }
    }
}

impl State {
    fn accept(&mut self, event: Event<'_>) -> Result<bool, AnthropicSseResponseDecodeError> {
        use AnthropicSseResponseDecodeError as E;
        match event.kind {
            "ping" => Ok(false),
            "error" => {
                let error = event
                    .error
                    .ok_or(E::InvalidEvent("missing provider error"))?;
                if !self.started {
                    let error = crate::llm::text::component::ResponseError::from(error);
                    return Err(E::Provider {
                        code: error.code,
                        message: error.message.to_owned(),
                    });
                }
                self.done = true;
                Ok(true)
            }
            "message_start" if !self.started => {
                let message = event.message.ok_or(E::InvalidEvent("missing message"))?;
                if message.kind != "message"
                    || message.role != "assistant"
                    || message.id.is_empty()
                    || message.model.is_empty()
                {
                    return Err(E::InvalidEvent("invalid message metadata"));
                }
                self.id.push_str(message.id);
                self.model.push_str(message.model);
                self.usage = message.usage.unwrap_or_default();
                self.started = true;
                Ok(true)
            }
            "content_block_start"
                if self.started
                    && !self.stopping
                    && self.block.is_none()
                    && event.index == Some(self.next_index) =>
            {
                let block = event
                    .content_block
                    .ok_or(E::InvalidEvent("missing content block"))?;
                self.block = event.index;
                match block.kind {
                    "text" => {
                        self.block_kind = BlockKind::Text;
                        if block.citations.is_some_and(|value| {
                            value
                                .0
                                .items()
                                .is_some_and(|mut items| items.next().is_some())
                        }) {
                            return Err(E::UnsupportedContent);
                        }
                        let Text(text) = block.text.ok_or(E::InvalidEvent("missing block text"))?;
                        Ok(!text.is_empty())
                    }
                    "tool_use" => {
                        self.block_kind = BlockKind::Tool;
                        if block.id.as_ref().is_none_or(|Text(id)| id.is_empty())
                            || block.name.as_ref().is_none_or(|Text(name)| name.is_empty())
                            || !block
                                .input
                                .and_then(|input| input.0.members())
                                .is_some_and(|mut fields| fields.next().is_none())
                        {
                            return Err(E::InvalidEvent(
                                "expected tool id, name, and empty initial input",
                            ));
                        }
                        Ok(true)
                    }
                    "thinking" => {
                        let Text(text) = block
                            .thinking
                            .ok_or(E::InvalidEvent("missing thinking text"))?;
                        if !matches!(block.signature, Some(Text(""))) {
                            return Err(E::InvalidEvent(
                                "expected empty initial thinking signature",
                            ));
                        }
                        self.block_kind = BlockKind::Thinking { signed: false };
                        Ok(!text.is_empty())
                    }
                    "redacted_thinking" if block.data.is_some() => {
                        self.block_kind = BlockKind::Redacted;
                        Ok(true)
                    }
                    _ => Err(E::UnsupportedContent),
                }
            }
            "content_block_delta" if self.block.is_some() && event.index == self.block => {
                let delta = event
                    .delta
                    .ok_or(E::InvalidEvent("missing content delta"))?;
                match (self.block_kind, delta.kind) {
                    (BlockKind::Text, Some(Text("text_delta"))) if delta.text.is_some() => Ok(true),
                    (BlockKind::Text, Some(Text("citations_delta")))
                        if delta.citation.is_some() =>
                    {
                        Ok(true)
                    }
                    (BlockKind::Tool, Some(Text("input_json_delta")))
                        if delta.partial_json.is_some() =>
                    {
                        Ok(true)
                    }
                    (BlockKind::Thinking { signed: false }, Some(Text("thinking_delta")))
                        if delta.thinking.is_some() =>
                    {
                        Ok(true)
                    }
                    (BlockKind::Thinking { signed: false }, Some(Text("signature_delta")))
                        if delta
                            .signature
                            .as_ref()
                            .is_some_and(|Text(signature)| !signature.is_empty()) =>
                    {
                        self.block_kind = BlockKind::Thinking { signed: true };
                        Ok(true)
                    }
                    _ => Err(E::UnsupportedContent),
                }
            }

            "content_block_stop" if self.block.is_some() && event.index == self.block => {
                if matches!(self.block_kind, BlockKind::Thinking { signed: false }) {
                    return Err(E::InvalidEvent("missing thinking signature"));
                }
                self.block = None;
                self.next_index = self
                    .next_index
                    .checked_add(1)
                    .ok_or(E::InvalidEvent("block index overflow"))?;
                Ok(false)
            }
            "message_delta" if self.started && self.block.is_none() => {
                let delta = event
                    .delta
                    .ok_or(E::InvalidEvent("missing message delta"))?;
                if let Some(usage) = event.usage {
                    self.usage.update(usage);
                }
                self.stopping |= delta.stop_reason.is_some();
                Ok(delta.stop_reason.is_some() || event.usage.is_some())
            }
            "message_stop" if self.stopping && self.block.is_none() => {
                self.done = true;
                Ok(false)
            }
            "message_start"
            | "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_delta"
            | "message_stop" => Err(E::InvalidEvent("unexpected event")),
            _ => Ok(false),
        }
    }

    fn component<'a>(
        &'a self,
        event: Event<'a>,
    ) -> Result<SSETextResponseComponent<&'a str>, AnthropicSseResponseDecodeError> {
        use AnthropicSseResponseDecodeError as E;
        let mut output = TextDelta::default();
        let mut usage = None;
        let mut native_finish_reason = None;
        let error = event
            .error
            .filter(|_| event.kind == "error")
            .map(Into::into);
        match event.kind {
            "message_start" => output.role = Some(Role::Assistant),
            "content_block_start" => {
                if let Some(block) = event.content_block {
                    if matches!(self.block_kind, BlockKind::Tool) {
                        output.tool_calls = Some(Collection::Single(ToolCallDelta {
                            index: event.index.ok_or(E::InvalidState)?,
                            id: block.id.map(|Text(id)| id),
                            name: block.name.map(|Text(name)| name),
                            kind: Some(ToolType::Function),
                            arguments: None,
                        }));
                    } else if matches!(self.block_kind, BlockKind::Thinking { .. }) {
                        output.reasoning_details = block.thinking.map(|Text(text)| {
                            Self::reasoning(
                                event.index,
                                ReasoningDetailContent::Text {
                                    text,
                                    signature: None,
                                },
                            )
                        });
                    } else if matches!(self.block_kind, BlockKind::Redacted) {
                        output.reasoning_details = block.data.map(|Text(data)| {
                            Self::reasoning(event.index, ReasoningDetailContent::Encrypted { data })
                        });
                    } else {
                        output.content = block.text.map(|Text(text)| Content::Text(text));
                        output.content_index = event.index;
                    }
                }
            }
            "content_block_delta" => {
                if let Some(delta) = event.delta {
                    if matches!(self.block_kind, BlockKind::Tool) {
                        output.tool_calls = Some(Collection::Single(ToolCallDelta {
                            index: event.index.ok_or(E::InvalidState)?,
                            id: None,
                            kind: None,
                            name: None,
                            arguments: delta.partial_json.map(|Text(json)| json),
                        }));
                    } else if matches!(self.block_kind, BlockKind::Thinking { .. }) {
                        let content = match delta.kind {
                            Some(Text("thinking_delta")) => {
                                delta
                                    .thinking
                                    .map(|Text(text)| ReasoningDetailContent::Text {
                                        text,
                                        signature: None,
                                    })
                            }
                            Some(Text("signature_delta")) => {
                                delta.signature.map(|Text(signature)| {
                                    ReasoningDetailContent::Text {
                                        text: "",
                                        signature: Some(signature),
                                    }
                                })
                            }
                            _ => None,
                        };
                        output.reasoning_details =
                            content.map(|content| Self::reasoning(event.index, content));
                    } else {
                        output.content_index = event.index;
                        match delta.kind {
                            Some(Text("citations_delta")) => {
                                output.citation = delta.citation.map(|value| CitationDelta {
                                    format: CitationFormat::Anthropic,
                                    index: None,
                                    value: value.0,
                                });
                            }
                            _ => output.content = delta.text.map(|Text(text)| Content::Text(text)),
                        }
                    }
                }
            }
            "message_delta" => {
                native_finish_reason = event
                    .delta
                    .and_then(|value| value.stop_reason)
                    .map(|Text(text)| text);
                if self.usage.input_tokens.is_some() && self.usage.output_tokens.is_some() {
                    usage = Some(self.usage.try_into().map_err(E::InvalidEvent)?);
                }
            }
            _ => {}
        }
        let finish_reason = native_finish_reason.map(StopReason::normalize);
        Ok(SSETextResponseComponent::from_chunk(
            ResponseMetadata {
                incomplete: None,
                id: &self.id,
                created: None,
                model: &self.model,
                provider: None,
                system_fingerprint: None,
                service_tier: None,
            },
            if error.is_some() || (event.kind == "message_delta" && finish_reason.is_none()) {
                Collection::Owned(Vec::new())
            } else {
                Collection::Single(ResponseChoice {
                    index: 0,
                    output,
                    finish_reason,
                    native_finish_reason,
                    logprobs: None,
                })
            },
            usage,
            error,
        ))
    }
    fn reasoning(
        index: Option<u32>,
        content: ReasoningDetailContent<&str>,
    ) -> Collection<ReasoningDetail<&str>, &str> {
        Collection::Single(ReasoningDetail {
            content,
            id: None,
            format: Some("anthropic-claude-v1"),
            index,
        })
    }
}

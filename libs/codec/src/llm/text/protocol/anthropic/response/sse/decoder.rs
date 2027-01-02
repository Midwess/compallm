use super::super::wire::{StopReason, Usage};
use super::component::Event;
use super::streamed::StreamedEvent;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::{
    CitationDelta, CitationFormat, Collection, Content, ReasoningDetail, ReasoningDetailContent,
    ResponseChoice, ResponseMetadata, Role, SSETextResponseComponent, TextDelta, ToolCallDelta,
    ToolType,
};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::sse::decoder::{SseFrameError, SseFramer};
use compallm_serde_rules::borrowed::Text;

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
    HostedCall,
    HostedResult,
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
    /// The number of tool calls so far.
    calls: u32,
    unsigned_thinking: bool,
    hosted_start: String,
    hosted_args: String,
    hosted_complete: Vec<u8>,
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
            calls: 0,
            unsigned_thinking: false,
            hosted_start: String::new(),
            hosted_args: String::new(),
            hosted_complete: Vec::new(),
            started: false,
            stopping: false,
            done: false,
        }
    }
}

#[derive(Default)]
pub struct AnthropicSseResponseDecoder {
    sse: SseFramer,
    json: StreamedEvent,
    state: State,
    decode_state: DecodeState,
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
        self.decode_state.begin(Self::Error::InvalidState)?;
        let (frame, accepted) = loop {
            if self.state.done {
                self.decode_state.succeeded();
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
                self.decode_state.succeeded();
                return Ok(DecoderStatus::NeedInput);
            };
            let source = (!frame.streamed()).then(|| self.sse.current(&frame).data);
            if let Some(source) = source {
                self.json.prepare(source)?;
            } else {
                self.json.seal()?;
            }
            let name = self.sse.current(&frame).name;
            // These always give a component, so they are read only once.
            if name == Some(b"content_block_delta") && self.state.block_kind.streams_output() {
                break (frame, false);
            }
            let event: Event<'_> = self.json.event(source)?;
            event.require_name(name)?;
            if self.state.accept(&event)? {
                break (frame, true);
            }
        };
        let current = self.sse.current(&frame);
        let source = (!frame.streamed()).then_some(current.data);
        let event: Event<'_> = self.json.event(source)?;
        if !accepted {
            event.require_name(current.name)?;
            if !self.state.accept(&event)? {
                return Err(Self::Error::InvalidState);
            }
        }
        let component = self.state.component(&event);
        if component.is_ok() {
            self.decode_state.succeeded();
        }
        component
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.decode_state.finish(
            self.state.done,
            Self::Error::InvalidState,
            Self::Error::IncompleteStream,
        )
    }
}

impl BlockKind {
    /// Whether every valid delta of the block is output for the client.
    fn streams_output(self) -> bool {
        matches!(self, Self::Text | Self::Tool | Self::Thinking { .. })
    }
}

impl Event<'_> {
    fn require_name(&self, name: Option<&[u8]>) -> Result<(), AnthropicSseResponseDecodeError> {
        if name == Some(self.kind.as_bytes()) {
            Ok(())
        } else {
            Err(AnthropicSseResponseDecodeError::InvalidEvent(
                "event name does not match JSON type",
            ))
        }
    }
}

impl State {
    fn accept(&mut self, event: &Event<'_>) -> Result<bool, AnthropicSseResponseDecodeError> {
        use AnthropicSseResponseDecodeError as E;
        match event.kind {
            "ping" => Ok(false),
            "error" => {
                let error = event
                    .error
                    .as_ref()
                    .ok_or(E::InvalidEvent("missing provider error"))?;
                if !self.started {
                    let error = crate::llm::text::component::ResponseError::from(*error);
                    return Err(E::Provider {
                        code: error.code,
                        message: error.message.to_owned(),
                    });
                }
                self.done = true;
                Ok(true)
            }
            "message_start" if !self.started => {
                let message = event
                    .message
                    .as_ref()
                    .ok_or(E::InvalidEvent("missing message"))?;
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
                    && !self.unsigned_thinking
                    && self.block.is_none()
                    && event.index == Some(self.next_index) =>
            {
                let block = event
                    .content_block
                    .as_ref()
                    .ok_or(E::InvalidEvent("missing content block"))?;
                self.block = event.index;
                match block.kind {
                    "text" => {
                        self.block_kind = BlockKind::Text;
                        if block.citations.as_ref().is_some_and(|value| {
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
                                .as_ref()
                                .and_then(|input| input.0.members())
                                .is_some_and(|mut fields| fields.next().is_none())
                        {
                            return Err(E::InvalidEvent(
                                "expected tool id, name, and empty initial input",
                            ));
                        }
                        self.calls += 1;
                        Ok(true)
                    }
                    "server_tool_use" => {
                        let source = event
                            .block_source
                            .ok_or(E::InvalidEvent("missing hosted call"))?;
                        if block.id.is_none() || block.name.is_none() || block.input.is_none() {
                            return Err(E::InvalidEvent("incomplete hosted call"));
                        }
                        self.hosted_start.clear();
                        self.hosted_start.push_str(source.as_str());
                        self.hosted_args.clear();
                        self.block_kind = BlockKind::HostedCall;
                        Ok(false)
                    }
                    kind if super::super::wire::StopReason::is_hosted_tool_kind(kind) => {
                        self.block_kind = BlockKind::HostedResult;
                        Ok(true)
                    }
                    "thinking" => {
                        let Text(text) = block
                            .thinking
                            .ok_or(E::InvalidEvent("missing thinking text"))?;
                        if !matches!(block.signature, None | Some(Text(""))) {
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
                    .as_ref()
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
                    (BlockKind::HostedCall, Some(Text("input_json_delta"))) => {
                        let Text(json) = delta
                            .partial_json
                            .ok_or(E::InvalidEvent("missing hosted tool arguments"))?;
                        if self.hosted_args.len().saturating_add(json.len()) > 8 * 1024 * 1024 {
                            return Err(E::EventTooLarge);
                        }
                        self.hosted_args.push_str(json);
                        Ok(false)
                    }
                    (BlockKind::HostedResult, _) => Ok(false),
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
                self.unsigned_thinking |=
                    matches!(self.block_kind, BlockKind::Thinking { signed: false });
                self.block = None;
                self.next_index = self
                    .next_index
                    .checked_add(1)
                    .ok_or(E::InvalidEvent("block index overflow"))?;
                if matches!(self.block_kind, BlockKind::HostedCall) {
                    self.complete_hosted_call()?;
                    return Ok(true);
                }
                Ok(false)
            }
            "message_delta" if self.started && self.block.is_none() => {
                let delta = event
                    .delta
                    .as_ref()
                    .ok_or(E::InvalidEvent("missing message delta"))?;
                if self.unsigned_thinking
                    && delta
                        .stop_reason
                        .as_ref()
                        .is_some_and(|Text(reason)| *reason != "max_tokens")
                {
                    return Err(E::InvalidEvent("missing thinking signature"));
                }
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

    fn complete_hosted_call(&mut self) -> Result<(), AnthropicSseResponseDecodeError> {
        use AnthropicSseResponseDecodeError as E;
        self.hosted_complete.clear();
        if self.hosted_args.is_empty() {
            return Ok(());
        }
        let input = crate::json::JsonView::parse_object(&self.hosted_args)
            .ok_or(E::InvalidEvent("invalid hosted tool arguments"))?;
        let block = crate::json::JsonView::from_validated(self.hosted_start.as_str());
        let fields = block
            .members()
            .ok_or(E::InvalidEvent("invalid hosted tool block"))?;
        self.hosted_complete.push(b'{');
        for (index, (key, value)) in fields.enumerate() {
            if index != 0 {
                self.hosted_complete.push(b',');
            }
            self.hosted_complete
                .extend_from_slice(key.as_str().as_bytes());
            self.hosted_complete.push(b':');
            let value = if key.decode_string(&mut [0; 5]).ok() == Some("input") {
                input
            } else {
                value
            };
            self.hosted_complete
                .extend_from_slice(value.as_str().as_bytes());
        }
        self.hosted_complete.push(b'}');
        Ok(())
    }

    fn component<'a>(
        &'a self,
        event: &Event<'a>,
    ) -> Result<DecoderStatus<SSETextResponseComponent<&'a str>>, AnthropicSseResponseDecodeError>
    {
        use AnthropicSseResponseDecodeError as E;
        let mut output = TextDelta::default();
        let mut usage = None;
        let mut native_finish_reason = None;
        let error = event
            .error
            .as_ref()
            .filter(|_| event.kind == "error")
            .map(|error| (*error).into());
        match event.kind {
            "message_start" => output.role = Some(Role::Assistant),
            "content_block_start" => {
                if let Some(block) = &event.content_block {
                    if matches!(self.block_kind, BlockKind::HostedResult) {
                        output.hosted_tool_block = event.block_source;
                    } else if matches!(self.block_kind, BlockKind::Tool) {
                        output.tool_calls = Some(Collection::Single(ToolCallDelta {
                            index: self.calls.saturating_sub(1),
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
                if let Some(delta) = &event.delta {
                    if matches!(self.block_kind, BlockKind::Tool) {
                        output.tool_calls = Some(Collection::Single(ToolCallDelta {
                            index: self.calls.saturating_sub(1),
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
                                output.citation =
                                    delta.citation.as_ref().map(|value| CitationDelta {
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
            "content_block_stop" if matches!(self.block_kind, BlockKind::HostedCall) => {
                let source = if self.hosted_complete.is_empty() {
                    &self.hosted_start
                } else {
                    std::str::from_utf8(&self.hosted_complete).map_err(|_| E::InvalidState)?
                };
                output.hosted_tool_block = crate::json::JsonView::parse_object(source);
            }
            "message_delta" => {
                native_finish_reason = event
                    .delta
                    .as_ref()
                    .and_then(|value| value.stop_reason)
                    .map(|Text(text)| text);
                if self.usage.input_tokens.is_some() && self.usage.output_tokens.is_some() {
                    usage = Some(self.usage.try_into().map_err(E::InvalidEvent)?);
                }
            }
            _ => {}
        }
        let finish_reason = native_finish_reason.map(StopReason::normalize);
        Ok(DecoderStatus::Component(
            SSETextResponseComponent::from_chunk(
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
            ),
        ))
    }

    fn reasoning(
        index: Option<u32>,
        content: ReasoningDetailContent<&str>,
    ) -> Collection<ReasoningDetail<&str>, &str> {
        Collection::Single(ReasoningDetail {
            content,
            id: None,
            format: Some(crate::llm::text::protocol::anthropic::THINKING_FORMAT),
            index,
        })
    }
}

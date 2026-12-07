use super::super::wire::UsageOutput;
use super::component::EventOutput;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{
    CitationFormat, Collection, Content, ReasoningDetailContent, Role, SSETextResponseComponent,
};
use crate::llm::text::response::sse::encoder::SseEncoder;

#[derive(Clone, Copy)]
enum Step {
    Start,
    OpenBlock,
    Text,
    Citation,
    OpenTool,
    OpenHosted,
    CloseHosted,
    OpenThinking,
    Thinking,
    Signature,
    Arguments,
    SwitchBlock,
    CloseBlock,
    Delta,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Text(Option<u32>),
    Tool(u32),
    Thinking { index: u32, signed: bool },
    Redacted(u32),
}

struct Tool<'a> {
    index: u32,
    start: Option<(&'a str, &'a str)>,
    arguments: Option<&'a str>,
}

enum Reason<'a> {
    Text(&'a str),
    Signature(&'a str),
    Redacted(&'a str),
}

#[derive(Default)]
struct Chunk<'a> {
    text: Option<&'a str>,
    content_index: Option<u32>,
    citation: Option<crate::json::JsonView<&'a str>>,
    hosted: Option<crate::json::JsonView<&'a str>>,
    tool: Option<Tool<'a>>,
    reasoning: Option<(u32, Reason<'a>)>,
    stop: Option<&'static str>,
}

impl Chunk<'_> {
    fn has_text_block(&self) -> bool {
        self.text.is_some() || self.citation.is_some()
    }

    fn text_step(&self) -> Step {
        if self.citation.is_some() {
            Step::Citation
        } else {
            Step::Text
        }
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a SSETextResponseComponent<S>> for Chunk<'a> {
    type Error = EncoderError;

    fn try_from(component: &'a SSETextResponseComponent<S>) -> Result<Self, Self::Error> {
        if component.metadata().incomplete.is_some() {
            return Err(EncoderError::Unsupported(
                "response-level incomplete status",
            ));
        }
        let choice = match component.choices() {
            None => return Ok(Self::default()),
            Some(Collection::Single(choice)) => choice,
            Some(Collection::Owned(values)) if values.len() == 1 => &values[0],
            Some(empty) if empty.is_empty() => return Ok(Self::default()),
            _ => return Err(EncoderError::Unsupported("multiple Anthropic choices")),
        };
        let delta = &choice.output;
        if choice.index != 0
            || choice.logprobs.is_some()
            || delta.role.is_some_and(|role| role != Role::Assistant)
            || delta.refusal.is_some()
            || delta.reasoning.is_some()
            || delta.reasoning_content.is_some()
        {
            return Err(EncoderError::Unsupported(
                "non-text Anthropic response delta",
            ));
        }
        let text = match &delta.content {
            Some(Content::Text(text)) => Some(text.as_ref()),
            None | Some(Content::Null) => None,
            _ => {
                return Err(EncoderError::Unsupported(
                    "non-text Anthropic response content",
                ));
            }
        };
        let tool = match &delta.tool_calls {
            None => None,
            Some(calls) => {
                let call = match calls {
                    Collection::Single(call) => call,
                    Collection::Owned(calls) if calls.len() == 1 => &calls[0],
                    _ => return Err(EncoderError::Unsupported("expected one typed tool delta")),
                };
                let arguments = call.arguments.as_ref().map(AsRef::as_ref);
                let start = match (call.id.as_ref(), call.name.as_ref()) {
                    (Some(id), Some(name))
                        if !id.as_ref().is_empty() && !name.as_ref().is_empty() =>
                    {
                        Some((id.as_ref(), name.as_ref()))
                    }
                    (None, None) if arguments.is_some() && call.kind.is_none() => None,
                    _ => return Err(EncoderError::InvalidInput("incomplete tool delta")),
                };
                if text.is_some() {
                    return Err(EncoderError::Unsupported("mixed text and tool delta"));
                }
                Some(Tool {
                    index: call.index,
                    start,
                    arguments,
                })
            }
        };
        let reasoning = if let Some(Collection::Single(detail)) = &delta.reasoning_details {
            if detail.format.as_ref().map(AsRef::as_ref) != Some("anthropic-claude-v1")
                || text.is_some()
                || tool.is_some()
            {
                return Err(EncoderError::Unsupported(
                    "incompatible or mixed thinking delta",
                ));
            }
            let index = detail
                .index
                .ok_or(EncoderError::InvalidInput("missing thinking index"))?;
            let piece = match &detail.content {
                ReasoningDetailContent::Text {
                    text,
                    signature: None,
                } => Reason::Text(text.as_ref()),
                ReasoningDetailContent::Text {
                    text,
                    signature: Some(signature),
                } if text.as_ref().is_empty() && !signature.as_ref().is_empty() => {
                    Reason::Signature(signature.as_ref())
                }
                ReasoningDetailContent::Encrypted { data } => Reason::Redacted(data.as_ref()),
                _ => return Err(EncoderError::Unsupported("unsupported thinking delta")),
            };
            Some((index, piece))
        } else if delta.reasoning_details.is_some() {
            return Err(EncoderError::Unsupported(
                "expected one typed thinking delta",
            ));
        } else {
            None
        };
        let citation = match &delta.citation {
            Some(citation)
                if citation.format == CitationFormat::Anthropic
                    && delta.content_index.is_some()
                    && text.is_none()
                    && tool.is_none()
                    && reasoning.is_none() =>
            {
                let value = citation.value.borrowed();
                if value.members().is_none() {
                    return Err(EncoderError::InvalidInput("expected citation object"));
                }
                Some(value)
            }
            Some(_) => {
                return Err(EncoderError::Unsupported(
                    "incompatible or mixed citation delta",
                ));
            }
            None => None,
        };
        let native = choice.native_finish_reason.as_ref().map(AsRef::as_ref);
        let normalized = choice.finish_reason.as_ref().map(AsRef::as_ref);
        let stop = match (native, normalized) {
            (Some("refusal"), _) | (_, Some("content_filter")) => Some("refusal"),
            (Some("max_tokens"), _) | (_, Some("length")) => Some("max_tokens"),
            (Some("end_turn"), _) | (_, Some("stop")) => Some("end_turn"),
            (Some("tool_use"), _) | (_, Some("tool_calls")) => Some("tool_use"),
            (None, None) => None,
            (_, Some("error")) if component.error().is_some() => None,
            _ => return Err(EncoderError::Unsupported("Anthropic stop reason")),
        };
        let hosted = delta
            .hosted_tool_block
            .as_ref()
            .map(crate::json::JsonView::borrowed);
        if let Some(block) = hosted {
            let kind = block
                .member("type")
                .ok_or(EncoderError::InvalidInput("missing hosted tool type"))?;
            if !kind
                .decode_string(&mut [0; 64])
                .is_ok_and(super::super::wire::StopReason::is_hosted_tool_kind)
                || text.is_some()
                || tool.is_some()
                || reasoning.is_some()
                || delta.citation.is_some()
            {
                return Err(EncoderError::InvalidInput("invalid hosted tool delta"));
            }
        }
        Ok(Self {
            hosted,
            text,
            content_index: delta.content_index,
            citation,
            tool,
            reasoning,
            stop,
        })
    }
}

#[derive(Default)]
pub struct AnthropicSseResponseEncoder {
    sse: SseEncoder,
    pending: Option<Step>,
    started: bool,
    block: Option<Block>,
    index: u32,
    stop: Option<&'static str>,
    usage: Option<UsageOutput>,
    provider_error: bool,
    finalizing: bool,
    finished: bool,
    failed: bool,
}

impl AnthropicSseResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn emit(
        &mut self,
        event: EventOutput<'_>,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        self.sse
            .write_event(event.header(), &event, output, written)
    }

    fn encode<S: AsRef<str>>(
        &mut self,
        component: &SSETextResponseComponent<S>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        if self.finalizing || self.provider_error {
            return Err(EncoderError::InvalidState);
        }
        let chunk = Chunk::try_from(component)?;
        if self.stop.is_some()
            && (chunk.has_text_block()
                || chunk.tool.is_some()
                || chunk.reasoning.is_some()
                || chunk.stop.is_some_and(|stop| self.stop != Some(stop)))
        {
            return Err(EncoderError::InvalidInput(
                "content or conflicting stop reason after message delta",
            ));
        }
        let stop = chunk.stop.filter(|_| self.stop.is_none());
        let delta = stop.is_some() || (self.stop.is_some() && component.usage().is_some());
        if self.pending.is_none()
            && let Some(tool) = &chunk.tool
        {
            let matching = self.block == Some(Block::Tool(tool.index));
            if matching == tool.start.is_some() {
                return Err(EncoderError::InvalidInput(
                    "unexpected tool start or argument fragment",
                ));
            }
        }
        if self.pending.is_none() && component.error().is_none() {
            if delta && matches!(chunk.reasoning, Some((_, Reason::Text(_)))) {
                return Err(EncoderError::InvalidInput("missing thinking signature"));
            }
            let same = chunk.reasoning.as_ref().is_some_and(|(index, _)| matches!(self.block, Some(Block::Thinking { index: current, .. }) if current == *index));
            if let Some((index, piece)) = &chunk.reasoning
                && (matches!(self.block, Some(Block::Thinking { index: current, signed: true } | Block::Redacted(current)) if current == *index)
                    || (same && matches!(piece, Reason::Redacted(_))))
            {
                return Err(EncoderError::InvalidInput(
                    "thinking block already completed",
                ));
            }
            if matches!(self.block, Some(Block::Thinking { signed: false, .. }))
                && ((!same
                    && (chunk.has_text_block()
                        || chunk.tool.is_some()
                        || chunk.reasoning.is_some()
                        || chunk.hosted.is_some()))
                    || (delta && !matches!(chunk.reasoning, Some((_, Reason::Signature(_))))))
            {
                return Err(EncoderError::InvalidInput("missing thinking signature"));
            }
        }
        if component.error().is_none()
            && let Some(usage) = component.usage()
        {
            self.usage = Some(usage.into());
        }
        let mut step = if let Some(pending) = self.pending {
            Some(pending)
        } else if component.error().is_some() {
            if chunk.has_text_block()
                || chunk.tool.is_some()
                || chunk.reasoning.is_some()
                || chunk.hosted.is_some()
                || delta
                || component.usage().is_some()
            {
                return Err(EncoderError::InvalidInput(
                    "provider error mixed with content or usage",
                ));
            }
            Some(Step::Error)
        } else if !self.started {
            if component.metadata().id.as_ref().is_empty()
                || component.metadata().model.as_ref().is_empty()
            {
                return Err(EncoderError::InvalidInput("missing message id or model"));
            }
            Some(Step::Start)
        } else {
            self.content_step(&chunk, delta)
        };
        let mut written = 0;
        while let Some(current) = step {
            self.pending = Some(current);
            let event = match current {
                Step::Start => EventOutput::start(component.metadata()),
                Step::OpenBlock if chunk.has_text_block() => EventOutput::block_start(self.index),
                Step::Citation => EventOutput::citation(
                    self.index,
                    chunk.citation.ok_or(EncoderError::InvalidState)?,
                ),
                Step::Text => {
                    EventOutput::text(self.index, chunk.text.ok_or(EncoderError::InvalidState)?)
                }
                Step::OpenHosted => EventOutput::HostedBlockStart {
                    index: self.index,
                    content_block: chunk.hosted.ok_or(EncoderError::InvalidState)?,
                },
                Step::CloseHosted => EventOutput::ContentBlockStop { index: self.index },
                Step::OpenTool => {
                    let (id, name) = chunk
                        .tool
                        .as_ref()
                        .and_then(|tool| tool.start)
                        .ok_or(EncoderError::InvalidState)?;
                    EventOutput::tool_start(self.index, id, name)
                }
                Step::Arguments => {
                    let arguments = chunk
                        .tool
                        .as_ref()
                        .and_then(|tool| tool.arguments)
                        .ok_or(EncoderError::InvalidState)?;
                    EventOutput::arguments(self.index, arguments)
                }
                Step::OpenThinking => EventOutput::thinking_start(
                    self.index,
                    match chunk.reasoning {
                        Some((_, Reason::Redacted(data))) => Some(data),
                        _ => None,
                    },
                ),
                Step::Thinking => match chunk.reasoning {
                    Some((_, Reason::Text(text))) => EventOutput::thinking(self.index, text),
                    _ => return Err(EncoderError::InvalidState),
                },
                Step::Signature => match chunk.reasoning {
                    Some((_, Reason::Signature(signature))) => {
                        EventOutput::signature(self.index, signature)
                    }
                    _ => return Err(EncoderError::InvalidState),
                },
                Step::SwitchBlock => EventOutput::ContentBlockStop { index: self.index },
                Step::CloseBlock if delta => EventOutput::ContentBlockStop { index: self.index },
                Step::Delta if delta => EventOutput::delta(stop, self.usage),
                Step::Error => {
                    EventOutput::error(component.error().ok_or(EncoderError::InvalidState)?)
                }
                _ => return Err(EncoderError::InvalidState),
            };
            if !self
                .emit(event, output, &mut written)
                .inspect_err(|_| self.failed = true)?
            {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            step = match current {
                Step::Start => {
                    self.started = true;
                    self.content_step(&chunk, delta)
                }
                Step::OpenBlock => {
                    self.block = Some(Block::Text(chunk.content_index));
                    Some(chunk.text_step())
                }
                Step::Text | Step::Citation | Step::Arguments => self.delta_step(delta),
                Step::OpenHosted => Some(Step::CloseHosted),
                Step::CloseHosted => {
                    self.close_block()?;
                    self.delta_step(delta)
                }
                Step::OpenTool => {
                    let tool = chunk.tool.as_ref().ok_or(EncoderError::InvalidState)?;
                    self.block = Some(Block::Tool(tool.index));
                    if tool.arguments.is_some() {
                        Some(Step::Arguments)
                    } else {
                        self.delta_step(delta)
                    }
                }
                Step::OpenThinking => {
                    let (index, piece) =
                        chunk.reasoning.as_ref().ok_or(EncoderError::InvalidState)?;
                    self.block = Some(match piece {
                        Reason::Redacted(_) => Block::Redacted(*index),
                        _ => Block::Thinking {
                            index: *index,
                            signed: false,
                        },
                    });
                    match piece {
                        Reason::Text(_) => Some(Step::Thinking),
                        Reason::Signature(_) => Some(Step::Signature),
                        Reason::Redacted(_) => self.delta_step(delta),
                    }
                }
                Step::Thinking => self.delta_step(delta),
                Step::Signature => {
                    let (index, _) = chunk.reasoning.as_ref().ok_or(EncoderError::InvalidState)?;
                    self.block = Some(Block::Thinking {
                        index: *index,
                        signed: true,
                    });
                    self.delta_step(delta)
                }
                Step::SwitchBlock => {
                    self.close_block()?;
                    self.content_step(&chunk, delta)
                }
                Step::CloseBlock => {
                    self.close_block()?;
                    Some(Step::Delta)
                }
                Step::Delta => {
                    self.stop = self.stop.or(stop);
                    None
                }
                Step::Error => {
                    self.provider_error = true;
                    None
                }
            };
        }
        self.pending = None;
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn delta_step(&self, delta: bool) -> Option<Step> {
        delta.then_some(if self.block.is_some() {
            Step::CloseBlock
        } else {
            Step::Delta
        })
    }

    fn content_step(&self, chunk: &Chunk<'_>, delta: bool) -> Option<Step> {
        if chunk.hosted.is_some() {
            return Some(if self.block.is_some() {
                Step::SwitchBlock
            } else {
                Step::OpenHosted
            });
        }
        if chunk.has_text_block() {
            return Some(match self.block {
                None => Step::OpenBlock,
                Some(Block::Text(index))
                    if chunk.content_index.is_none() || chunk.content_index == index =>
                {
                    chunk.text_step()
                }
                Some(_) => Step::SwitchBlock,
            });
        }
        if let Some(tool) = &chunk.tool {
            return Some(match self.block {
                None => Step::OpenTool,
                Some(Block::Tool(index)) if index == tool.index => Step::Arguments,
                _ => Step::SwitchBlock,
            });
        }
        if let Some((index, piece)) = &chunk.reasoning {
            return Some(match self.block {
                None => Step::OpenThinking,
                Some(Block::Thinking { index: active, .. }) if active == *index => match piece {
                    Reason::Signature(_) => Step::Signature,
                    _ => Step::Thinking,
                },
                _ => Step::SwitchBlock,
            });
        }
        self.delta_step(delta)
    }

    fn close_block(&mut self) -> Result<(), EncoderError> {
        self.block = None;
        self.index = self
            .index
            .checked_add(1)
            .ok_or(EncoderError::LimitExceeded("content block index"))?;
        Ok(())
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.pending.is_some() {
            return Err(EncoderError::InvalidState);
        }
        if self.finished || self.provider_error {
            self.finished = true;
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        if self.stop.is_none() {
            return Err(EncoderError::IncompleteInput);
        }
        self.finalizing = true;
        let mut written = 0;
        if self
            .emit(EventOutput::MessageStop, output, &mut written)
            .inspect_err(|_| self.failed = true)?
        {
            self.finished = true;
            Ok(EncoderStatus::Finished { written })
        } else {
            Ok(EncoderStatus::NeedOutput { written })
        }
    }
}

impl<S: AsRef<str>> Encoder<SSETextResponseComponent<S>> for AnthropicSseResponseEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut SSETextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        if self.failed {
            return Err(EncoderError::InvalidState);
        }
        match component {
            Some(component) => self.encode(component, output),
            None => self.finalize(output),
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed {
            Err(EncoderError::InvalidState)
        } else if !self.finished {
            Err(EncoderError::IncompleteInput)
        } else {
            Ok(())
        }
    }
}

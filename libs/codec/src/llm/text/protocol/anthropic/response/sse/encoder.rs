use super::super::wire::UsageOutput;
use super::component::EventOutput;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{Collection, Content, Role, SSETextResponseComponent};
use crate::llm::text::response::sse::encoder::SseEncoder;

#[derive(Clone, Copy)]
enum Step {
    Start,
    OpenBlock,
    Text,
    CloseBlock,
    Delta,
    Error,
}

#[derive(Default)]
struct Chunk<'a> {
    text: Option<&'a str>,
    stop: Option<&'static str>,
}

impl<'a, S: AsRef<str>> TryFrom<&'a SSETextResponseComponent<S>> for Chunk<'a> {
    type Error = EncoderError;

    fn try_from(component: &'a SSETextResponseComponent<S>) -> Result<Self, Self::Error> {
        let choice = match &component.choices {
            Collection::Single(choice) => choice,
            Collection::Owned(values) if values.len() == 1 => &values[0],
            empty if empty.is_empty() => return Ok(Self::default()),
            _ => return Err(EncoderError::Unsupported("multiple Anthropic choices")),
        };
        let delta = &choice.output;
        if choice.index != 0
            || choice.logprobs.is_some()
            || delta.role.is_some_and(|role| role != Role::Assistant)
            || delta.refusal.is_some()
            || delta.tool_calls.is_some()
            || delta.reasoning.is_some()
            || delta.reasoning_content.is_some()
            || delta.reasoning_details.is_some()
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
        let native = choice.native_finish_reason.as_ref().map(AsRef::as_ref);
        let normalized = choice.finish_reason.as_ref().map(AsRef::as_ref);
        let stop = match (native, normalized) {
            (Some("refusal"), _) | (_, Some("content_filter")) => Some("refusal"),
            (Some("max_tokens"), _) | (_, Some("length")) => Some("max_tokens"),
            (Some("end_turn"), _) | (_, Some("stop")) => Some("end_turn"),
            (None, None) => None,
            (_, Some("error")) if component.error.is_some() => None,
            _ => return Err(EncoderError::Unsupported("Anthropic stop reason")),
        };
        Ok(Self { text, stop })
    }
}

#[derive(Default)]
pub struct AnthropicSseResponseEncoder {
    sse: SseEncoder,
    pending: Option<Step>,
    started: bool,
    block: bool,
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
            && (chunk.text.is_some() || chunk.stop.is_some_and(|stop| self.stop != Some(stop)))
        {
            return Err(EncoderError::InvalidInput(
                "content or conflicting stop reason after message delta",
            ));
        }
        let stop = chunk.stop.filter(|_| self.stop.is_none());
        let delta = stop.is_some() || (self.stop.is_some() && component.usage.is_some());
        if component.error.is_none()
            && let Some(usage) = &component.usage
        {
            self.usage = Some(usage.into());
        }
        let mut step = if let Some(pending) = self.pending {
            Some(pending)
        } else if component.error.is_some() {
            if chunk.text.is_some() || delta || component.usage.is_some() {
                return Err(EncoderError::InvalidInput(
                    "provider error mixed with content or usage",
                ));
            }
            Some(Step::Error)
        } else if !self.started {
            if component.metadata.id.as_ref().is_empty()
                || component.metadata.model.as_ref().is_empty()
            {
                return Err(EncoderError::InvalidInput("missing message id or model"));
            }
            Some(Step::Start)
        } else if chunk.text.is_some() {
            Some(if self.block {
                Step::Text
            } else {
                Step::OpenBlock
            })
        } else {
            self.delta_step(delta)
        };
        let mut written = 0;
        while let Some(current) = step {
            self.pending = Some(current);
            let event = match current {
                Step::Start => EventOutput::start(&component.metadata),
                Step::OpenBlock if chunk.text.is_some() => EventOutput::block_start(self.index),
                Step::Text => {
                    EventOutput::text(self.index, chunk.text.ok_or(EncoderError::InvalidState)?)
                }
                Step::CloseBlock if delta => EventOutput::ContentBlockStop { index: self.index },
                Step::Delta if delta => EventOutput::delta(stop, self.usage),
                Step::Error => {
                    EventOutput::error(component.error.as_ref().ok_or(EncoderError::InvalidState)?)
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
                    if chunk.text.is_some() {
                        Some(Step::OpenBlock)
                    } else {
                        self.delta_step(delta)
                    }
                }
                Step::OpenBlock => {
                    self.block = true;
                    Some(Step::Text)
                }
                Step::Text => self.delta_step(delta),
                Step::CloseBlock => {
                    self.block = false;
                    self.index = self
                        .index
                        .checked_add(1)
                        .ok_or(EncoderError::LimitExceeded("content block index"))?;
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
        delta.then_some(if self.block {
            Step::CloseBlock
        } else {
            Step::Delta
        })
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

use super::super::wire::{ErrorOutput, StopReason, ThinkingOutput, UsageOutput};
use super::component::{BlockOutput, ContentOutput, ToolOutput};
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{CitationFormat, ResponseScope, Role, TextResponseComponent};
use crate::llm::text::response::text::encoder::{Field, TextResponseWriter};

enum Finish {
    Response(Option<&'static str>),
    Choice(Option<&'static str>),
}

#[derive(Default)]
pub struct AnthropicTextResponseEncoder {
    writer: TextResponseWriter,
    pending: Option<Field>,
    position: usize,
    metadata: bool,
    choice: bool,
    blocks: bool,
    stop: bool,
    usage: bool,
    error: bool,
    finish: Option<Finish>,
    finishing: bool,
}

impl AnthropicTextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn validate<S: AsRef<str>>(
        &self,
        component: &TextResponseComponent<S>,
    ) -> Result<Field, EncoderError> {
        let field = Field::of(component);
        if self.writer.finalizing()
            || self.error
            || self.pending.is_some_and(|value| value != field)
        {
            return Err(EncoderError::InvalidState);
        }
        let duplicate = match component {
            TextResponseComponent::Metadata(value) => {
                if value.incomplete.is_some() {
                    return Err(EncoderError::Unsupported(
                        "response-level incomplete status",
                    ));
                }
                if value.id.as_ref().is_empty() || value.model.as_ref().is_empty() {
                    return Err(EncoderError::InvalidInput("missing message id or model"));
                }
                self.metadata
            }
            TextResponseComponent::Choice(value) => {
                if value.output.incomplete {
                    return Err(EncoderError::Unsupported("output item incomplete status"));
                }
                let message = &value.output.message;
                if value.index != 0
                    || value.logprobs.is_some()
                    || message.role != Role::Assistant
                    || value.output.refusal.is_some()
                    || message.tool_call_id.is_some()
                    || message.reasoning.is_some()
                    || message.reasoning_content.is_some()
                {
                    return Err(EncoderError::Unsupported(
                        "non-text Anthropic response choice",
                    ));
                }
                self.choice
                    || self.blocks
                    || self.stop
                    || matches!(self.finish, Some(Finish::Response(_)))
            }
            TextResponseComponent::HostedToolBlock(block) => {
                if !super::component::Block::is_hosted_tool_block(block.borrowed()) {
                    return Err(EncoderError::InvalidInput("invalid hosted tool block"));
                }
                self.choice || !self.writer.can_append()
            }
            TextResponseComponent::TextBlock(_)
            | TextResponseComponent::AnnotatedTextBlock { .. }
            | TextResponseComponent::ToolCall(_)
            | TextResponseComponent::ReasoningBlock(_) => self.choice || !self.writer.can_append(),
            TextResponseComponent::CompletionStatus { .. }
            | TextResponseComponent::IncompleteReason { .. } => {
                return Err(EncoderError::Unsupported(
                    "standalone completion status or incomplete reason",
                ));
            }
            TextResponseComponent::StopReason { .. }
            | TextResponseComponent::FinishReason {
                scope: ResponseScope::Response,
                ..
            } => self.choice || self.stop,
            TextResponseComponent::FinishReason { .. } => {
                return Err(EncoderError::Unsupported("Anthropic finish reason scope"));
            }
            TextResponseComponent::Usage(_) => self.usage,
            TextResponseComponent::Error(_) => {
                self.writer.started() && self.pending != Some(Field::Error)
            }
        };
        if duplicate {
            Err(EncoderError::InvalidInput(
                "unexpected Anthropic response component",
            ))
        } else {
            Ok(field)
        }
    }

    fn write_field<S: AsRef<str>>(
        &mut self,
        component: &TextResponseComponent<S>,
        stop: Option<&str>,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        use TextResponseComponent as C;
        match (component, self.position) {
            (C::Metadata(_), 0) => self.writer.value(Some("type"), &"message", output, written),
            (C::Metadata(value), 1) => {
                self.writer
                    .value(Some("id"), &value.id.as_ref(), output, written)
            }
            (C::Metadata(value), 2) => {
                self.writer
                    .value(Some("model"), &value.model.as_ref(), output, written)
            }
            (C::Choice(_) | C::StopReason { .. } | C::FinishReason { .. }, 0) => {
                self.writer
                    .value(Some("role"), &"assistant", output, written)
            }
            (C::Choice(value), 1) => self.writer.value(
                Some("content"),
                &ContentOutput(&value.output.message),
                output,
                written,
            ),
            (C::Choice(_), 2) => self
                .writer
                .value(Some("stop_reason"), &stop, output, written),
            (C::Choice(_), 3) => self.writer.value(
                Some("stop_sequence"),
                &Option::<&str>::None,
                output,
                written,
            ),
            (C::TextBlock(text), 0) => {
                self.writer
                    .value(None, &BlockOutput::from(text.as_ref()), output, written)
            }
            (
                C::AnnotatedTextBlock {
                    text,
                    citations,
                    format: CitationFormat::Anthropic,
                },
                0,
            ) => self.writer.value(
                None,
                &BlockOutput::annotated(text.as_ref(), citations.borrowed())?,
                output,
                written,
            ),
            (C::ToolCall(call), 0) => {
                self.writer
                    .value(None, &ToolOutput::try_from(call)?, output, written)
            }
            (C::HostedToolBlock(block), 0) => self.writer.value(None, block, output, written),
            (C::ReasoningBlock(detail), 0) => {
                self.writer
                    .value(None, &ThinkingOutput::try_from(detail)?, output, written)
            }
            (C::StopReason { .. } | C::FinishReason { .. }, 1) => {
                self.writer
                    .value(Some("stop_reason"), &stop, output, written)
            }
            (C::StopReason { .. } | C::FinishReason { .. }, 2) => self.writer.value(
                Some("stop_sequence"),
                &Option::<&str>::None,
                output,
                written,
            ),
            (C::Usage(value), 0) => {
                self.writer
                    .value(Some("usage"), &UsageOutput::from(value), output, written)
            }
            (C::Error(_), 0) => self.writer.value(Some("type"), &"error", output, written),
            (C::Error(value), 1) => {
                self.writer
                    .value(Some("error"), &ErrorOutput::from(value), output, written)
            }
            _ => Err(EncoderError::InvalidState),
        }
    }

    fn encode<S: AsRef<str>>(
        &mut self,
        component: &TextResponseComponent<S>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        let field = self.validate(component)?;
        let (native, normalized) = match component {
            TextResponseComponent::Choice(value) => {
                (&value.native_finish_reason, &value.finish_reason)
            }
            TextResponseComponent::StopReason { native, normalized }
            | TextResponseComponent::FinishReason {
                native, normalized, ..
            } => (native, normalized),
            _ => (&None, &None),
        };
        let stop = match (&self.finish, field) {
            (Some(Finish::Choice(stop)), Field::Choice) => *stop,
            _ => map_stop(
                native.as_ref().map(AsRef::as_ref),
                normalized.as_ref().map(AsRef::as_ref),
            )?,
        };
        self.pending = Some(field);
        let mut written = 0;
        if !self.writer.prepare(
            Some((
                "content",
                matches!(
                    field,
                    Field::TextBlock
                        | Field::AnnotatedTextBlock
                        | Field::ToolCall
                        | Field::HostedToolBlock
                        | Field::ReasoningBlock
                ),
            )),
            output,
            &mut written,
        )? {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        let count = match field {
            Field::Metadata | Field::StopReason => 3,
            Field::CompletionStatus | Field::IncompleteReason => {
                return Err(EncoderError::InvalidState);
            }
            Field::Choice => 4,
            Field::Error => 2,
            Field::Usage
            | Field::TextBlock
            | Field::AnnotatedTextBlock
            | Field::ToolCall
            | Field::HostedToolBlock
            | Field::ReasoningBlock => 1,
        };
        while self.position < count {
            if !self.write_field(component, stop, output, &mut written)? {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.position += 1;
        }
        match field {
            Field::Metadata => self.metadata = true,
            Field::CompletionStatus | Field::IncompleteReason => {
                return Err(EncoderError::InvalidState);
            }
            Field::Choice => {
                self.choice = true;
                self.finish = None;
            }
            Field::TextBlock
            | Field::AnnotatedTextBlock
            | Field::ToolCall
            | Field::HostedToolBlock
            | Field::ReasoningBlock => self.blocks = true,
            Field::StopReason => self.stop = true,
            Field::Usage => self.usage = true,
            Field::Error => self.error = true,
        }
        self.pending = None;
        self.position = 0;
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.pending.is_some() || self.finish.is_some() {
            return Err(EncoderError::InvalidState);
        }
        if !self.error && !(self.metadata && (self.choice || self.stop)) {
            return Err(EncoderError::IncompleteInput);
        }
        self.writer
            .finalize((!self.error && !self.choice).then_some("content"), output)
    }
}

impl<S: AsRef<str>> Encoder<TextResponseComponent<S>> for AnthropicTextResponseEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut TextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        if self.writer.failed() {
            return Err(EncoderError::InvalidState);
        }
        if self.finishing && component.is_some() {
            return Err(EncoderError::InvalidState);
        }
        if let Some(TextResponseComponent::FinishReason {
            scope,
            normalized,
            native,
        }) = component.as_deref()
        {
            if self.error
                || self.pending.is_some()
                || self.choice
                || self.stop
                || self.finish.is_some()
            {
                return Err(EncoderError::InvalidState);
            }
            let mapped = map_stop(
                native.as_ref().map(AsRef::as_ref),
                normalized.as_ref().map(AsRef::as_ref),
            )?;
            self.finish = Some(match scope {
                ResponseScope::Response => Finish::Response(mapped),
                ResponseScope::Choice(0) if !self.blocks => Finish::Choice(mapped),
                _ => return Err(EncoderError::Unsupported("Anthropic finish reason scope")),
            });
            return Ok(EncoderStatus::ComponentFinished { written: 0 });
        }
        match component {
            Some(component) => self.encode(component, output),
            None => {
                self.finishing = true;
                let written = if let Some(Finish::Response(native)) = self.finish {
                    if !self.metadata || self.error {
                        return Err(EncoderError::IncompleteInput);
                    }
                    let reason = TextResponseComponent::StopReason {
                        native,
                        normalized: None,
                    };
                    match self.encode(&reason, output)? {
                        status @ EncoderStatus::NeedOutput { .. } => return Ok(status),
                        EncoderStatus::ComponentFinished { written } => {
                            self.finish = None;
                            written
                        }
                        _ => return Err(EncoderError::InvalidState),
                    }
                } else {
                    0
                };
                match self.finalize(&mut output[written..])? {
                    EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    }),
                    EncoderStatus::Finished { written: count } => Ok(EncoderStatus::Finished {
                        written: written + count,
                    }),
                    _ => Err(EncoderError::InvalidState),
                }
            }
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.writer.finish()
    }
}

fn map_stop(
    native: Option<&str>,
    normalized: Option<&str>,
) -> Result<Option<&'static str>, EncoderError> {
    let stop = StopReason::encode(native, normalized);
    if stop.is_none() && (native.is_some() || normalized.is_some()) {
        return Err(EncoderError::Unsupported("Anthropic stop reason"));
    }
    Ok(stop)
}

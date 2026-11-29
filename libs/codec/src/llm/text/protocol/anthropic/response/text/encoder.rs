use super::super::wire::{ErrorOutput, StopReason, UsageOutput};
use super::component::ContentOutput;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{Role, TextResponseComponent};
use crate::llm::text::response::text::encoder::{Field, TextResponseWriter};

#[derive(Default)]
pub struct AnthropicTextResponseEncoder {
    writer: TextResponseWriter,
    pending: Option<Field>,
    position: usize,
    metadata: bool,
    choice: bool,
    usage: bool,
    error: bool,
    finalizing: bool,
    finished: bool,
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
        if self.finalizing || self.error || self.pending.is_some_and(|value| value != field) {
            return Err(EncoderError::InvalidState);
        }
        let duplicate = match component {
            TextResponseComponent::Metadata(value) => {
                if value.id.as_ref().is_empty() || value.model.as_ref().is_empty() {
                    return Err(EncoderError::InvalidInput("missing message id or model"));
                }
                self.metadata
            }
            TextResponseComponent::Choice(value) => {
                let message = &value.output.message;
                if value.index != 0
                    || value.logprobs.is_some()
                    || message.role != Role::Assistant
                    || value.output.refusal.is_some()
                    || message.tool_calls.is_some()
                    || message.tool_call_id.is_some()
                    || message.reasoning.is_some()
                    || message.reasoning_content.is_some()
                    || message.reasoning_details.is_some()
                {
                    return Err(EncoderError::Unsupported(
                        "non-text Anthropic response choice",
                    ));
                }
                self.choice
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
            (C::Choice(_), 0) => self
                .writer
                .value(Some("role"), &"assistant", output, written),
            (C::Choice(value), 1) => self.writer.value(
                Some("content"),
                &ContentOutput(value.output.message.content.as_ref()),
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
        let stop = if let TextResponseComponent::Choice(value) = component {
            let native = value.native_finish_reason.as_ref().map(AsRef::as_ref);
            let normalized = value.finish_reason.as_ref().map(AsRef::as_ref);
            let stop = StopReason::encode(native, normalized);
            if stop.is_none() && (native.is_some() || normalized.is_some()) {
                return Err(EncoderError::Unsupported("Anthropic stop reason"));
            }
            stop
        } else {
            None
        };
        self.pending = Some(field);
        let mut written = 0;
        if !self.writer.prepare(None, output, &mut written)? {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        let count = match field {
            Field::Metadata => 3,
            Field::Choice => 4,
            Field::Error => 2,
            Field::Usage => 1,
        };
        while self.position < count {
            if !self.write_field(component, stop, output, &mut written)? {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.position += 1;
        }
        match field {
            Field::Metadata => self.metadata = true,
            Field::Choice => self.choice = true,
            Field::Usage => self.usage = true,
            Field::Error => self.error = true,
        }
        self.pending = None;
        self.position = 0;
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.pending.is_some() {
            return Err(EncoderError::InvalidState);
        }
        if !self.error && !(self.metadata && self.choice) {
            return Err(EncoderError::IncompleteInput);
        }
        if self.finished {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        self.finalizing = true;
        let status = self.writer.finalize(None, output)?;
        self.finished = matches!(status, EncoderStatus::Finished { .. });
        Ok(status)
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
        match component {
            Some(component) => self.encode(component, output),
            None => self.finalize(output),
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.writer.failed() {
            Err(EncoderError::InvalidState)
        } else if !self.finished {
            Err(EncoderError::IncompleteInput)
        } else {
            self.writer.finish()
        }
    }
}

use super::super::serialize::{ErrorOutput, ResponseItemOutput, UsageOutput};
use super::super::status::IncompleteOutput;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{ResponseMetadata, TextResponseComponent};
use crate::llm::text::response::text::encoder::{Field, TextResponseWriter};
use serde::Serialize;

#[derive(Default)]
pub struct OpenAIResponseTextEncoder {
    writer: TextResponseWriter,
    pending: Option<Field>,
    metadata_index: usize,
    index: u32,
    metadata: bool,
    usage: bool,
    error: bool,
    finalizing: bool,
    finished: bool,
}

impl OpenAIResponseTextEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn begin<S: AsRef<str>>(
        &mut self,
        component: &TextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        let field = Field::of(component);
        if self.finalizing || self.pending.is_some_and(|pending| pending != field) {
            return Err(EncoderError::InvalidState);
        }
        if self.pending.is_some() {
            return Ok(());
        }
        let allowed = !self.error
            && match component {
                TextResponseComponent::Metadata(metadata) => {
                    if metadata.created.is_none()
                        || metadata.id.as_ref().is_empty()
                        || metadata.model.as_ref().is_empty()
                    {
                        return Err(EncoderError::InvalidInput("missing response metadata"));
                    }
                    !self.metadata
                }
                TextResponseComponent::Choice(choice) => {
                    if choice.index != self.index
                        || self.index == u32::MAX
                        || choice.logprobs.is_some()
                        || !matches!(
                            choice.finish_reason.as_ref().map(AsRef::as_ref),
                            None | Some("stop")
                        )
                        || choice.native_finish_reason.is_some()
                    {
                        return Err(EncoderError::Unsupported(
                            "unsupported Responses API output item",
                        ));
                    }
                    ResponseItemOutput::try_from(&choice.output)?;
                    self.writer.can_append()
                }
                TextResponseComponent::TextBlock(_)
                | TextResponseComponent::AnnotatedTextBlock { .. }
                | TextResponseComponent::ToolCall(_)
                | TextResponseComponent::ReasoningBlock(_)
                | TextResponseComponent::StopReason { .. } => {
                    return Err(EncoderError::Unsupported(
                        "standalone response blocks or stop reasons",
                    ));
                }
                TextResponseComponent::Usage(_) => !self.usage,
                TextResponseComponent::Error(_) => !self.writer.started(),
            };
        if !allowed {
            return Err(EncoderError::InvalidInput(
                "unexpected Responses API component",
            ));
        }
        self.pending = Some(field);
        Ok(())
    }

    fn metadata<S: Serialize + AsRef<str>>(
        &mut self,
        metadata: &ResponseMetadata<S>,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        loop {
            let done = match self.metadata_index {
                0 => self
                    .writer
                    .value(Some("object"), &"response", output, written)?,
                1 => self
                    .writer
                    .value(Some("id"), &metadata.id, output, written)?,
                2 => self
                    .writer
                    .value(Some("created_at"), &metadata.created, output, written)?,
                3 => self
                    .writer
                    .value(Some("model"), &metadata.model, output, written)?,
                4 => self.writer.value(
                    Some("status"),
                    &if metadata.incomplete.is_some() {
                        "incomplete"
                    } else {
                        "completed"
                    },
                    output,
                    written,
                )?,
                5 => {
                    if let Some(value) = &metadata.service_tier {
                        self.writer
                            .value(Some("service_tier"), value, output, written)?
                    } else {
                        true
                    }
                }
                6 => {
                    if let Some(reason) = &metadata.incomplete {
                        self.writer.value(
                            Some("incomplete_details"),
                            &IncompleteOutput::from(reason),
                            output,
                            written,
                        )?
                    } else {
                        true
                    }
                }
                _ => return Ok(true),
            };
            if !done {
                return Ok(false);
            }
            self.metadata_index += 1;
        }
    }

    fn encode<S: Serialize + AsRef<str>>(
        &mut self,
        component: &TextResponseComponent<S>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        self.begin(component)?;
        let mut written = 0;
        let choice = matches!(component, TextResponseComponent::Choice(_));
        if !self
            .writer
            .prepare(Some(("output", choice)), output, &mut written)?
        {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        let complete = match component {
            TextResponseComponent::TextBlock(_)
            | TextResponseComponent::AnnotatedTextBlock { .. }
            | TextResponseComponent::ToolCall(_)
            | TextResponseComponent::ReasoningBlock(_)
            | TextResponseComponent::StopReason { .. } => {
                return Err(EncoderError::Unsupported(
                    "standalone response blocks or stop reasons",
                ));
            }
            TextResponseComponent::Metadata(value) => self.metadata(value, output, &mut written)?,
            TextResponseComponent::Choice(value) => self.writer.value(
                None,
                &ResponseItemOutput::try_from(&value.output)?,
                output,
                &mut written,
            )?,
            TextResponseComponent::Usage(value) => self.writer.value(
                Some("usage"),
                &UsageOutput::from(value),
                output,
                &mut written,
            )?,
            TextResponseComponent::Error(value) => self.writer.value(
                Some("error"),
                &ErrorOutput::from(value),
                output,
                &mut written,
            )?,
        };
        if !complete {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        match self.pending.take() {
            Some(Field::Choice) => self.index += 1,
            Some(Field::Metadata) => self.metadata = true,
            Some(Field::Usage) => self.usage = true,
            Some(Field::Error) => self.error = true,
            _ => {}
        }
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.pending.is_some() {
            return Err(EncoderError::InvalidState);
        }
        if !self.error && !self.metadata {
            return Err(EncoderError::IncompleteInput);
        }
        self.finalizing = true;
        let status = self
            .writer
            .finalize((!self.error).then_some("output"), output)?;
        self.finished = matches!(status, EncoderStatus::Finished { .. });
        Ok(status)
    }
}

impl<S: Serialize + AsRef<str>> Encoder<TextResponseComponent<S>> for OpenAIResponseTextEncoder {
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
        if !self.finished {
            return Err(if self.writer.failed() {
                EncoderError::InvalidState
            } else {
                EncoderError::IncompleteInput
            });
        }
        self.writer.finish()
    }
}

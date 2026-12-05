use super::super::serialize::{ErrorOutput, ResponseItemOutput, UsageOutput};
use super::super::status::IncompleteOutput;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{
    CompletionStatus, IncompleteReason, ResponseMetadata, ResponseScope, TextResponseComponent,
};
use crate::llm::text::response::text::encoder::{ChoiceFinish, Field, TextResponseWriter};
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
    status: Option<CompletionStatus>,
    reason: Option<IncompleteReason>,
    completion_field: u8,
    finalizing: bool,
    inferred_reason: Option<IncompleteReason>,
    choice_finish: ChoiceFinish,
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
        if self.writer.finalizing() || self.pending.is_some_and(|pending| pending != field) {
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
                    let finish = self.finish_reason(choice)?;
                    let incomplete = finish
                        .and_then(IncompleteReason::from_finish_reason)
                        .is_some();
                    if choice.index != self.index
                        || self.index == u32::MAX
                        || choice.logprobs.is_some()
                        || (!incomplete && !matches!(finish, None | Some("stop" | "STOP")))
                        || (incomplete && self.index != 0)
                        || self.inferred_reason.is_some()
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
                | TextResponseComponent::HostedToolBlock(_)
                | TextResponseComponent::ToolCall(_)
                | TextResponseComponent::ReasoningBlock(_)
                | TextResponseComponent::CompletionStatus { .. }
                | TextResponseComponent::IncompleteReason { .. }
                | TextResponseComponent::FinishReason { .. }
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
                4 => {
                    if let Some(value) = &metadata.service_tier {
                        self.writer
                            .value(Some("service_tier"), value, output, written)?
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
            | TextResponseComponent::HostedToolBlock(_)
            | TextResponseComponent::ToolCall(_)
            | TextResponseComponent::ReasoningBlock(_)
            | TextResponseComponent::CompletionStatus { .. }
            | TextResponseComponent::IncompleteReason { .. }
            | TextResponseComponent::FinishReason { .. }
            | TextResponseComponent::StopReason { .. } => {
                return Err(EncoderError::Unsupported(
                    "standalone response blocks or stop reasons",
                ));
            }
            TextResponseComponent::Metadata(value) => {
                let complete = self.metadata(value, output, &mut written)?;
                if complete && let Some(reason) = &value.incomplete {
                    self.set_status(CompletionStatus::Incomplete)?;
                    self.set_reason(reason)?;
                }
                complete
            }
            TextResponseComponent::Choice(value) => {
                let reason = self
                    .finish_reason(value)?
                    .and_then(IncompleteReason::from_finish_reason);
                let item =
                    ResponseItemOutput::try_from(&value.output)?.with_incomplete(reason.is_some());
                let complete = self.writer.value(None, &item, output, &mut written)?;
                if complete {
                    self.inferred_reason = reason;
                }
                complete
            }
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
            Some(Field::Choice) => {
                self.index += 1;
                self.choice_finish.clear();
            }
            Some(Field::Metadata) => self.metadata = true,
            Some(Field::Usage) => self.usage = true,
            Some(Field::Error) => self.error = true,
            _ => {}
        }
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.pending.is_some() || self.choice_finish.index.is_some() {
            return Err(EncoderError::InvalidState);
        }
        if !self.error && !self.metadata {
            return Err(EncoderError::IncompleteInput);
        }
        self.finalizing = true;
        let mut written = 0;
        if !self.error && self.completion_field < 2 {
            let reason = self.reason.as_ref().or(self.inferred_reason.as_ref());
            let status = self.status.unwrap_or(if self.inferred_reason.is_some() {
                CompletionStatus::Incomplete
            } else {
                CompletionStatus::Completed
            });
            if (reason.is_some() && status != CompletionStatus::Incomplete)
                || matches!((&self.reason, &self.inferred_reason), (Some(explicit), Some(inferred)) if explicit != inferred)
            {
                return Err(EncoderError::InvalidInput(
                    "incomplete reason without incomplete status",
                ));
            }
            if !self
                .writer
                .prepare(Some(("output", false)), output, &mut written)?
            {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            if self.completion_field == 0 {
                let name = match status {
                    CompletionStatus::Completed => "completed",
                    CompletionStatus::Incomplete => "incomplete",
                };
                if !self
                    .writer
                    .value(Some("status"), &name, output, &mut written)?
                {
                    return Ok(EncoderStatus::NeedOutput { written });
                }
                self.completion_field = 1;
            }
            if let Some(reason) = reason
                && !self.writer.value(
                    Some("incomplete_details"),
                    &IncompleteOutput::from(reason),
                    output,
                    &mut written,
                )?
            {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.completion_field = 2;
        }
        match self
            .writer
            .finalize((!self.error).then_some("output"), &mut output[written..])?
        {
            EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                written: written + count,
            }),
            EncoderStatus::Finished { written: count } => Ok(EncoderStatus::Finished {
                written: written + count,
            }),
            EncoderStatus::ComponentFinished { .. } => Err(EncoderError::InvalidState),
        }
    }

    fn set_status(&mut self, status: CompletionStatus) -> Result<(), EncoderError> {
        if self.status.is_some() {
            return Err(EncoderError::InvalidInput("duplicate completion status"));
        }
        self.status = Some(status);
        Ok(())
    }

    fn finish_reason<'a, S: AsRef<str>>(
        &'a self,
        choice: &'a crate::llm::text::component::ResponseChoice<
            crate::llm::text::component::ResponseMessage<S>,
            S,
        >,
    ) -> Result<Option<&'a str>, EncoderError> {
        let (normalized, native) = self.choice_finish.reasons(choice.index)?;
        Ok(normalized
            .or_else(|| choice.finish_reason.as_ref().map(AsRef::as_ref))
            .or(native)
            .or_else(|| choice.native_finish_reason.as_ref().map(AsRef::as_ref)))
    }

    fn set_reason<S: AsRef<str>>(
        &mut self,
        reason: &IncompleteReason<S>,
    ) -> Result<(), EncoderError> {
        if self.reason.is_some() {
            return Err(EncoderError::InvalidInput("duplicate incomplete reason"));
        }
        self.reason = Some(match reason {
            IncompleteReason::OutputLimit => IncompleteReason::OutputLimit,
            IncompleteReason::ContentFilter => IncompleteReason::ContentFilter,
            IncompleteReason::Other(value) => IncompleteReason::Other(value.as_ref().to_owned()),
            IncompleteReason::Unspecified => IncompleteReason::Unspecified,
        });
        Ok(())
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
        if self.finalizing && component.is_some() {
            return Err(EncoderError::InvalidState);
        }
        match component {
            Some(TextResponseComponent::FinishReason {
                scope: ResponseScope::Choice(index),
                normalized,
                native,
            }) if self.pending.is_none() && !self.error => self.choice_finish.store(
                *index,
                normalized.as_ref().map(AsRef::as_ref),
                native.as_ref().map(AsRef::as_ref),
            ),
            Some(TextResponseComponent::CompletionStatus {
                scope: ResponseScope::Response,
                status,
            }) if self.pending.is_none() && !self.error => {
                self.set_status(*status)?;
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(TextResponseComponent::IncompleteReason {
                scope: ResponseScope::Response,
                reason,
            }) if self.pending.is_none() && !self.error => {
                self.set_reason(reason)?;
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(component) => self.encode(component, output),
            None => self.finalize(output),
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.writer.finish()
    }
}

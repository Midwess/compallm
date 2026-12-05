use super::super::wire::{ErrorOutput, UsageOutput};
use super::component::ChoiceOutput;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{Content, ResponseMetadata, TextResponseComponent};
use crate::llm::text::response::text::encoder::{ChoiceFinish, Field, TextResponseWriter};
use serde::Serialize;

#[derive(Default)]
pub struct CompatibleOpenAITextResponseEncoder {
    writer: TextResponseWriter,
    pending: Option<Field>,
    created: Option<u64>,
    metadata_index: usize,
    metadata: bool,
    usage: bool,
    error: bool,
    finish: ChoiceFinish,
}

impl CompatibleOpenAITextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn begin<S>(&mut self, component: &TextResponseComponent<S>) -> Result<(), EncoderError> {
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
                    if metadata.incomplete.is_some() {
                        return Err(EncoderError::Unsupported(
                            "response-level incomplete status",
                        ));
                    }
                    !self.metadata
                }
                TextResponseComponent::Choice(choice) => {
                    if choice.output.incomplete {
                        return Err(EncoderError::Unsupported("output item incomplete status"));
                    }
                    if !matches!(
                        choice.output.message.content,
                        None | Some(
                            Content::Null
                                | Content::Text(_)
                                | Content::Object(_)
                                | Content::Array(_)
                        )
                    ) || choice.output.message.tool_call_id.is_some()
                    {
                        return Err(EncoderError::Unsupported("non-text chat response message"));
                    }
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
                "unexpected chat response component",
            ));
        }
        self.pending = Some(field);
        Ok(())
    }

    fn metadata<S: Serialize>(
        &mut self,
        metadata: &ResponseMetadata<S>,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        let created = *self.created.get_or_insert_with(|| {
            metadata
                .created
                .unwrap_or_else(crate::llm::text::component::ResponseMetadata::response_timestamp)
        });
        loop {
            let done = match self.metadata_index {
                0 => self
                    .writer
                    .value(Some("object"), &"chat.completion", output, written)?,
                1 => self
                    .writer
                    .value(Some("id"), &metadata.id, output, written)?,
                2 => self
                    .writer
                    .value(Some("created"), &created, output, written)?,
                3 => self
                    .writer
                    .value(Some("model"), &metadata.model, output, written)?,
                4..=6 => {
                    let (key, value) = match self.metadata_index {
                        4 => ("provider", &metadata.provider),
                        5 => ("system_fingerprint", &metadata.system_fingerprint),
                        _ => ("service_tier", &metadata.service_tier),
                    };
                    if let Some(value) = value {
                        self.writer.value(Some(key), value, output, written)?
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
            .prepare(Some(("choices", choice)), output, &mut written)?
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
            TextResponseComponent::Metadata(value) => self.metadata(value, output, &mut written)?,
            TextResponseComponent::Choice(value) => {
                let (finish, native) = self.finish.reasons(value.index)?;
                self.writer.value(
                    None,
                    &ChoiceOutput::new(value, finish, native),
                    output,
                    &mut written,
                )?
            }
            TextResponseComponent::Usage(value) => {
                self.writer
                    .value(Some("usage"), &UsageOutput(value), output, &mut written)?
            }
            TextResponseComponent::Error(value) => {
                self.writer
                    .value(Some("error"), &ErrorOutput(value), output, &mut written)?
            }
        };
        if !complete {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        match self.pending.take() {
            Some(Field::Choice) => self.finish.clear(),
            Some(Field::Metadata) => self.metadata = true,
            Some(Field::Usage) => self.usage = true,
            Some(Field::Error) => self.error = true,
            _ => {}
        }
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.pending.is_some() || self.finish.index.is_some() {
            return Err(EncoderError::InvalidState);
        }
        if !self.error && !self.metadata {
            return Err(EncoderError::IncompleteInput);
        }
        self.writer
            .finalize((!self.error).then_some("choices"), output)
    }
}

impl<S: Serialize + AsRef<str>> Encoder<TextResponseComponent<S>>
    for CompatibleOpenAITextResponseEncoder
{
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut TextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        if self.writer.failed() {
            return Err(EncoderError::InvalidState);
        }
        if let Some(TextResponseComponent::FinishReason {
            scope: crate::llm::text::component::ResponseScope::Choice(index),
            normalized,
            native,
        }) = component.as_deref()
        {
            if self.pending.is_some() || self.error || self.writer.finalizing() {
                return Err(EncoderError::InvalidState);
            }
            return self.finish.store(
                *index,
                normalized.as_ref().map(AsRef::as_ref),
                native.as_ref().map(AsRef::as_ref),
            );
        }
        match component {
            Some(component) => self.encode(component, output),
            None => self.finalize(output),
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.writer.finish()
    }
}

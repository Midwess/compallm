use super::super::wire::{Candidate, Error, Usage};
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::TextResponseComponent;
use crate::llm::text::response::text::encoder::{Field, TextResponseWriter};

#[derive(Default)]
pub struct GeminiTextResponseEncoder {
    writer: TextResponseWriter,
    pending: Option<Field>,
    metadata: bool,
    id_written: bool,
    usage: bool,
    error: bool,
}

impl GeminiTextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<S: AsRef<str>> Encoder<TextResponseComponent<S>> for GeminiTextResponseEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut TextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        use TextResponseComponent as C;
        if self.writer.failed() {
            return Err(EncoderError::InvalidState);
        }
        let Some(component) = component else {
            if self.pending.is_some() {
                return Err(EncoderError::InvalidState);
            }
            if !self.writer.started() {
                return Err(EncoderError::IncompleteInput);
            }
            return self
                .writer
                .finalize((!self.error).then_some("candidates"), output);
        };
        let field = Field::of(component);
        if self.writer.finalizing()
            || self.error
            || self.pending.is_some_and(|pending| pending != field)
        {
            return Err(EncoderError::InvalidState);
        }
        match component {
            C::Choice(value) => {
                Candidate::try_from(&*value)?;
                if !self.writer.can_append() {
                    return Err(EncoderError::InvalidState);
                }
            }
            C::Metadata(value) if !self.metadata => {
                if value.created.is_some()
                    || value.provider.is_some()
                    || value.system_fingerprint.is_some()
                    || value.service_tier.is_some()
                    || value.incomplete.is_some()
                {
                    return Err(EncoderError::Unsupported("Gemini response metadata"));
                }
            }
            C::Usage(_) if !self.usage => {}
            C::Error(_) if self.pending.is_some() || !self.writer.started() => {}
            C::Metadata(_) | C::Usage(_) | C::Error(_) => return Err(EncoderError::InvalidState),
            _ => return Err(EncoderError::Unsupported("Gemini response component")),
        }
        self.pending = Some(field);
        let mut written = 0;
        if !self.writer.prepare(
            Some(("candidates", field == Field::Choice)),
            output,
            &mut written,
        )? {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        let complete = match component {
            C::Choice(value) => {
                self.writer
                    .value(None, &Candidate::try_from(&*value)?, output, &mut written)?
            }
            C::Metadata(value) => {
                if !self.id_written {
                    if !value.id.as_ref().is_empty()
                        && !self.writer.value(
                            Some("responseId"),
                            &value.id.as_ref(),
                            output,
                            &mut written,
                        )?
                    {
                        return Ok(EncoderStatus::NeedOutput { written });
                    }
                    self.id_written = true;
                }
                value.model.as_ref().is_empty()
                    || self.writer.value(
                        Some("modelVersion"),
                        &value.model.as_ref(),
                        output,
                        &mut written,
                    )?
            }
            C::Usage(value) => self.writer.value(
                Some("usageMetadata"),
                &Usage::from(&*value),
                output,
                &mut written,
            )?,
            C::Error(value) => {
                self.writer
                    .value(Some("error"), &Error::from(&*value), output, &mut written)?
            }
            _ => return Err(EncoderError::InvalidState),
        };
        if !complete {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        self.pending = None;
        match field {
            Field::Metadata => self.metadata = true,
            Field::Usage => self.usage = true,
            Field::Error => self.error = true,
            _ => {}
        }
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.writer.finish()
    }
}

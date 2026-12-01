use super::component::{ContentOutput, GenerationConfig, InstructionOutput};
use crate::encoder::{Encoder, EncoderStatus};
use crate::json::JsonEncoder;
use crate::llm::text::component::{ReasoningEffort, Role, TextRequestComponent};
pub use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::encoder::TextRequestEncoder;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeminiRequestEncoderConfiguration<'model> {
    pub model: Option<&'model str>,
    pub reasoning_effort: Option<ReasoningEffort>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Contents,
    Instruction,
}

#[derive(Debug)]
pub struct GeminiRequestEncoder<'model> {
    request: TextRequestEncoder<Field>,
    configuration: GeminiRequestEncoderConfiguration<'model>,
    have_model: bool,
    have_contents: bool,
    have_instruction: bool,
}

impl<'model> GeminiRequestEncoder<'model> {
    pub fn new(
        json: JsonEncoder,
        configuration: GeminiRequestEncoderConfiguration<'model>,
    ) -> Self {
        Self {
            request: TextRequestEncoder::new(json, Field::Contents, "contents"),
            configuration,
            have_model: false,
            have_contents: false,
            have_instruction: false,
        }
    }

    /// Selects the model for the endpoint URL. The request body omits it.
    pub fn model<'a>(&'a self, source: &'a str) -> &'a str {
        self.configuration.model.unwrap_or(source)
    }

    pub fn finish(self) -> Result<(), RequestEncodeError> {
        self.request.finish()
    }

    fn encode<S: AsRef<str>>(
        &mut self,
        component: Option<&TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use TextRequestComponent as C;
        if self.request.check(component.is_some())? {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        match component {
            Some(C::Model(model))
                if self.request.field().is_none()
                    && !self.have_model
                    && !self.model(model.as_ref()).is_empty() =>
            {
                self.have_model = true;
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Message(message)) if message.role == Role::System => {
                if self.have_instruction || self.request.messages_started() {
                    if self.request.field().is_some() {
                        return Err(RequestEncodeError::InvalidState);
                    }
                    return Ok(EncoderStatus::ComponentFinished { written: 0 });
                }
                let value = InstructionOutput::try_from(message)
                    .map_err(|()| RequestEncodeError::InvalidState)?;
                self.request.set_field(Field::Instruction)?;
                let result =
                    self.request
                        .encode_value(Some("systemInstruction"), &value, output)?;
                self.have_instruction = matches!(result, EncoderStatus::ComponentFinished { .. });
                Ok(result)
            }
            Some(C::Message(message)) => {
                let value = ContentOutput::try_from(message)
                    .map_err(|()| RequestEncodeError::InvalidState)?;
                self.request.set_field(Field::Contents)?;
                let written = match self.request.prepare_messages(output)? {
                    EncoderStatus::ComponentFinished { written } => written,
                    status => return Ok(status),
                };
                match self
                    .request
                    .encode_value(None, &value, &mut output[written..])?
                {
                    EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    }),
                    EncoderStatus::ComponentFinished { written: count } => {
                        self.have_contents = true;
                        Ok(EncoderStatus::ComponentFinished {
                            written: written + count,
                        })
                    }
                    EncoderStatus::Finished { .. } => Err(RequestEncodeError::InvalidState),
                }
            }
            None if self.request.field().is_none() && self.have_model && self.have_contents => {
                self.finalize(output)
            }
            None => Err(RequestEncodeError::Incomplete),
            _ => Err(RequestEncodeError::InvalidState),
        }
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        self.request.start_finalizing();
        let written = if let Some(effort) = self.configuration.reasoning_effort {
            let config = GenerationConfig::try_from(effort)?;
            match self
                .request
                .encode_value(Some("generationConfig"), &config, output)?
            {
                EncoderStatus::ComponentFinished { written } => {
                    self.configuration.reasoning_effort = None;
                    written
                }
                status @ EncoderStatus::NeedOutput { .. } => return Ok(status),
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        } else {
            0
        };
        match self.request.close(&mut output[written..])? {
            EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                written: written + count,
            }),
            EncoderStatus::Finished { written: count } => Ok(EncoderStatus::Finished {
                written: written + count,
            }),
            EncoderStatus::ComponentFinished { .. } => Err(RequestEncodeError::InvalidState),
        }
    }
}

impl<S: AsRef<str>> Encoder<TextRequestComponent<S>> for GeminiRequestEncoder<'_> {
    type Error = RequestEncodeError;

    fn next(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        let result = self.encode(component.as_deref(), output);
        self.request.complete_component(&result);
        result
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.request.finish()
    }
}

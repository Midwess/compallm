use super::component::{ContentInput, InstructionInput};
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::{JsonDecoder, JsonToken};
use crate::llm::text::component::TextRequestComponent;
use crate::llm::text::request::decoder::{CaptureMode, RequestStep, TextRequestDecoder};

#[derive(Clone, Copy, Debug)]
enum Field {
    Contents,
    Instruction,
}

#[derive(Debug)]
pub struct GeminiRequestDecoder<'model> {
    request: TextRequestDecoder<Field>,
    pending_model: Option<&'model str>,
    have_contents: bool,
    have_instruction: bool,
}

impl<'model> GeminiRequestDecoder<'model> {
    pub fn new(json: JsonDecoder, model: &'model str) -> Self {
        Self {
            request: TextRequestDecoder::new(json),
            pending_model: Some(model),
            have_contents: false,
            have_instruction: false,
        }
    }
}

impl Decoder for GeminiRequestDecoder<'_> {
    type Component<'a>
        = TextRequestComponent<&'a str>
    where
        Self: 'a;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        self.request.begin()?;
        if let Some(model) = self.pending_model.take() {
            if model.is_empty() {
                return Err(DecoderError::InvalidInput("model is required"));
            }
            self.request.complete();
            return Ok(DecoderStatus::Component(TextRequestComponent::Model(model)));
        }
        let (field, source) = loop {
            let (step, source) = self.request.advance(input, eof)?;
            match step {
                RequestStep::NeedInput => {
                    self.request.complete();
                    return Ok(DecoderStatus::NeedInput);
                }
                RequestStep::Finished => {
                    self.request.complete();
                    return Ok(DecoderStatus::Finished);
                }
                RequestStep::Closed if !self.have_contents => {
                    return Err(DecoderError::InvalidInput("contents are required"));
                }
                RequestStep::Closed => {}
                RequestStep::Value(field) => break (field, source),
                RequestStep::Token => match self.request.current(source)? {
                    JsonToken::ArrayStart(Some("contents")) if !self.have_contents => {
                        self.request
                            .enter(Field::Contents, CaptureMode::Items, true)?;
                    }
                    JsonToken::ObjectStart(Some("systemInstruction")) if !self.have_instruction => {
                        self.request
                            .enter(Field::Instruction, CaptureMode::Value, false)?;
                        if let Some(source) =
                            self.request.advance_opened_object(input, source, eof)?
                        {
                            break (Field::Instruction, source);
                        }
                        self.request.complete();
                        return Ok(DecoderStatus::NeedInput);
                    }
                    _ => return Err(DecoderError::Unsupported("Gemini request field")),
                },
            }
        };
        let message = match field {
            Field::Contents => {
                self.have_contents = true;
                self.request
                    .deserialize_current::<ContentInput<'_>>(source)?
                    .into()
            }
            Field::Instruction => {
                self.have_instruction = true;
                self.request
                    .deserialize_current::<InstructionInput<'_>>(source)?
                    .into()
            }
        };
        self.request.complete();
        Ok(DecoderStatus::Component(TextRequestComponent::Message(
            message,
        )))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.request.finish()
    }
}

use super::super::wire::{ErrorWire, UsageWire};
use super::component::ChoiceWire;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::{JsonDecodeError, JsonToken};
use crate::llm::text::component::{ResponseMetadata, TextResponseComponent};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::text::decoder::{RetainedText, Step, TextResponseReader};
use std::ops::Range;

#[derive(Debug, thiserror::Error)]
pub enum TextResponseDecodeError {
    #[error("invalid JSON in chat response: {0}")]
    Json(#[from] JsonDecodeError),
    #[error("invalid chat response: {0}")]
    InvalidResponse(&'static str),
    #[error("incomplete chat response")]
    IncompleteResponse,
    #[error("invalid text response decoder state")]
    InvalidState,
}

#[derive(Clone, Copy)]
enum Pending {
    Choices,
    Usage,
    Error,
}

#[derive(Clone, Copy)]
enum MetadataField {
    Id,
    Model,
    Provider,
    Fingerprint,
    Tier,
}

struct Metadata {
    text: RetainedText,
    fields: [Option<Range<usize>>; 5],
    created: Option<u64>,
}

impl Metadata {
    fn new() -> Self {
        Self {
            text: RetainedText::default(),
            fields: Default::default(),
            created: None,
        }
    }

    fn push(&mut self, field: MetadataField, value: &str) {
        self.fields[field as usize] = Some(self.text.push(value));
    }

    fn get(&self, field: MetadataField) -> Option<&str> {
        self.fields[field as usize]
            .as_ref()
            .map(|range| &self.text[range.clone()])
    }
}

impl<'a> TryFrom<&'a Metadata> for ResponseMetadata<&'a str> {
    type Error = TextResponseDecodeError;

    fn try_from(value: &'a Metadata) -> Result<Self, Self::Error> {
        use MetadataField as F;
        Ok(Self {
            id: value
                .get(F::Id)
                .ok_or(Self::Error::InvalidResponse("missing id"))?,
            created: Some(
                value
                    .created
                    .ok_or(Self::Error::InvalidResponse("missing created"))?,
            ),
            model: value
                .get(F::Model)
                .ok_or(Self::Error::InvalidResponse("missing model"))?,
            provider: value.get(F::Provider),
            system_fingerprint: value.get(F::Fingerprint),
            service_tier: value.get(F::Tier),
            incomplete: None,
        })
    }
}

pub struct CompatibleOpenAITextResponseDecoder {
    pending_choice: Option<usize>,
    json: TextResponseReader<Pending>,
    metadata: Metadata,
    choices: bool,
    error: bool,
    decode_state: DecodeState,
}

impl Default for CompatibleOpenAITextResponseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl CompatibleOpenAITextResponseDecoder {
    pub fn new() -> Self {
        Self {
            json: TextResponseReader::new(),
            pending_choice: None,
            metadata: Metadata::new(),
            choices: false,
            error: false,
            decode_state: DecodeState::default(),
        }
    }
}

impl Decoder for CompatibleOpenAITextResponseDecoder {
    type Component<'a> = TextResponseComponent<&'a str>;
    type Error = TextResponseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use MetadataField as F;
        use TextResponseComponent as C;
        self.decode_state.begin(Self::Error::InvalidState)?;
        if let Some(consumed) = self.pending_choice.take() {
            let source = *input;
            *input = source.get(consumed..).ok_or(Self::Error::InvalidState)?;
            let mut choice: crate::llm::text::component::ResponseChoice<_, _> = self
                .json
                .deserialize_current::<ChoiceWire<'_>>(source)?
                .into();
            choice.finish_reason = None;
            choice.native_finish_reason = None;
            self.decode_state.succeeded();
            return Ok(DecoderStatus::Component(C::Choice(choice)));
        }
        let component = loop {
            let (step, source) = self.json.advance(input, eof)?;
            if let Step::Value(pending) = step {
                break match pending {
                    Pending::Choices => {
                        let choice: crate::llm::text::component::ResponseChoice<_, _> = self
                            .json
                            .deserialize_current::<ChoiceWire<'_>>(source)?
                            .into();
                        if choice.finish_reason.is_some() || choice.native_finish_reason.is_some() {
                            self.pending_choice = Some(source.len() - input.len());
                            *input = source;
                            C::FinishReason {
                                scope: crate::llm::text::component::ResponseScope::Choice(
                                    choice.index,
                                ),
                                normalized: choice.finish_reason,
                                native: choice.native_finish_reason,
                            }
                        } else {
                            C::Choice(choice)
                        }
                    }
                    Pending::Usage => C::Usage(
                        self.json
                            .deserialize_current::<UsageWire<'_>>(source)?
                            .into(),
                    ),
                    Pending::Error => C::Error(
                        self.json
                            .deserialize_current::<ErrorWire<'_>>(source)?
                            .into(),
                    ),
                };
            }
            let token = match step {
                Step::NeedInput => {
                    self.decode_state.succeeded();
                    return Ok(DecoderStatus::NeedInput);
                }
                Step::Finished if self.json.closed() => {
                    self.decode_state.succeeded();
                    return Ok(DecoderStatus::Finished);
                }
                Step::Finished => return Err(Self::Error::IncompleteResponse),
                Step::Closed => {
                    if !self.error {
                        if !self.choices {
                            return Err(Self::Error::InvalidResponse("missing choices"));
                        }
                        break C::Metadata((&self.metadata).try_into()?);
                    }
                    continue;
                }
                Step::Field => self.json.current(source)?,
                Step::Value(_) => unreachable!(),
            };
            match token {
                JsonToken::ArrayStart(Some("choices")) => {
                    self.choices = true;
                    self.json.capture(Pending::Choices, true)?;
                }
                JsonToken::ObjectStart(Some("error")) => {
                    self.error = true;
                    self.json.capture(Pending::Error, false)?;
                }
                JsonToken::ObjectStart(Some("usage")) => {
                    self.json.capture(Pending::Usage, false)?;
                }
                JsonToken::ValueString(Some("object"), "chat.completion")
                | JsonToken::ValueNull(Some(
                    "usage" | "error" | "provider" | "system_fingerprint" | "service_tier",
                )) => {}
                JsonToken::ValueString(Some("id"), value) => self.metadata.push(F::Id, value),
                JsonToken::ValueString(Some("model"), value) => self.metadata.push(F::Model, value),
                JsonToken::ValueString(Some("provider"), value) => {
                    self.metadata.push(F::Provider, value)
                }
                JsonToken::ValueString(Some("system_fingerprint"), value) => {
                    self.metadata.push(F::Fingerprint, value)
                }
                JsonToken::ValueString(Some("service_tier"), value) => {
                    self.metadata.push(F::Tier, value)
                }
                JsonToken::ValueNumber(Some("created"), value) if value.is_u64() => {
                    self.metadata.created = value.as_u64()
                }
                token
                    if matches!(
                        token.key(),
                        Some(
                            "id" | "model"
                                | "created"
                                | "object"
                                | "choices"
                                | "usage"
                                | "error"
                                | "provider"
                                | "system_fingerprint"
                                | "service_tier"
                        )
                    ) =>
                {
                    return Err(Self::Error::InvalidResponse("invalid response field"));
                }
                JsonToken::ObjectStart(Some(_)) | JsonToken::ArrayStart(Some(_)) => {
                    self.json.skip_container();
                }
                _ => {}
            }
        };
        self.decode_state.succeeded();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.decode_state.finish(
            self.json.closed() && self.pending_choice.is_none(),
            Self::Error::InvalidState,
            Self::Error::IncompleteResponse,
        )?;
        Ok(self.json.finish()?)
    }
}

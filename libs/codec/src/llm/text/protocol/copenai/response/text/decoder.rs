use super::super::wire::{ErrorWire, UsageWire};
use super::component::ChoiceWire;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::{JsonDecodeError, JsonToken};
use crate::llm::text::component::{ResponseMetadata, TextResponseComponent};
use crate::llm::text::response::text::decoder::{RetainedText, Step, TextResponseReader};
use std::{cell::Cell, ops::Range};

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
    json: TextResponseReader<Pending>,
    metadata: Metadata,
    choices: bool,
    error: bool,
    failed: Cell<bool>,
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
            metadata: Metadata::new(),
            choices: false,
            error: false,
            failed: Cell::new(false),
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
        if self.failed.replace(true) {
            return Err(Self::Error::InvalidState);
        }
        let component = loop {
            let (step, source) = self.json.advance(input, eof)?;
            if let Step::Value(pending) = step {
                break match pending {
                    Pending::Choices => C::Choice(
                        self.json
                            .deserialize_current::<ChoiceWire<'_>>(source)?
                            .into(),
                    ),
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
                    self.failed.set(false);
                    return Ok(DecoderStatus::NeedInput);
                }
                Step::Finished if self.json.closed() => {
                    self.failed.set(false);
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
        self.failed.set(false);
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed.get() {
            return Err(Self::Error::InvalidState);
        }
        if !self.json.closed() {
            return Err(Self::Error::IncompleteResponse);
        }
        self.json.finish()?;
        Ok(())
    }
}

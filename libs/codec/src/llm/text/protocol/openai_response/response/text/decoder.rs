use super::component::{ErrorWire, OutputWire, UsageWire};
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::{JsonDecodeError, JsonToken};
use crate::llm::text::component::{
    CompletionStatus, ResponseChoice, ResponseError, ResponseMetadata, ResponseScope,
    TextResponseComponent,
};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::text::decoder::{RetainedText, Step, TextResponseReader};
use std::ops::Range;

#[derive(Debug, thiserror::Error)]
pub enum OpenAIResponseTextDecodeError {
    #[error("invalid JSON in Responses API body: {0}")]
    Json(#[from] JsonDecodeError),
    #[error("invalid Responses API body: {0}")]
    InvalidResponse(&'static str),
    #[error("incomplete Responses API body")]
    IncompleteResponse,
    #[error("invalid text response decoder state")]
    InvalidState,
}

#[derive(Clone, Copy)]
enum Pending {
    Output,
    Usage,
    Error,
    Incomplete,
}

#[derive(Clone, Copy)]
enum MetadataField {
    Id,
    Model,
    Tier,
}

struct Metadata {
    text: RetainedText,
    fields: [Option<Range<usize>>; 3],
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
    type Error = OpenAIResponseTextDecodeError;

    fn try_from(value: &'a Metadata) -> Result<Self, Self::Error> {
        use MetadataField as F;
        Ok(Self {
            id: value
                .get(F::Id)
                .ok_or(Self::Error::InvalidResponse("missing id"))?,
            created: Some(
                value
                    .created
                    .ok_or(Self::Error::InvalidResponse("missing created_at"))?,
            ),
            model: value
                .get(F::Model)
                .ok_or(Self::Error::InvalidResponse("missing model"))?,
            provider: None,
            system_fingerprint: None,
            service_tier: value.get(F::Tier),
            incomplete: None,
        })
    }
}

pub struct OpenAIResponseTextDecoder {
    json: TextResponseReader<Pending>,
    metadata: Metadata,
    output: bool,
    object: bool,
    failed_status: bool,
    items: bool,
    error: bool,
    decode_state: DecodeState,
}

impl Default for OpenAIResponseTextDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAIResponseTextDecoder {
    pub fn new() -> Self {
        Self {
            json: TextResponseReader::new(),
            metadata: Metadata::new(),
            output: false,
            object: false,
            failed_status: false,
            items: false,
            error: false,
            decode_state: DecodeState::default(),
        }
    }
}

impl Decoder for OpenAIResponseTextDecoder {
    type Component<'a> = TextResponseComponent<&'a str>;
    type Error = OpenAIResponseTextDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use MetadataField as F;
        use TextResponseComponent as C;
        self.decode_state.begin(Self::Error::InvalidState)?;
        let component = loop {
            let (step, source) = self.json.advance(input, eof)?;
            if let Step::Value(pending) = step {
                break match pending {
                    Pending::Output
                        if self
                            .json
                            .view_current(source)?
                            .member("type")
                            .is_some_and(|kind| {
                                kind.decode_string(&mut [0; 32]).is_ok_and(is_hosted_item)
                            }) =>
                    {
                        C::HostedToolBlock(self.json.view_current(source)?)
                    }
                    Pending::Output => {
                        self.items = true;
                        let output = self
                            .json
                            .deserialize_current::<OutputWire<'_>>(source)?
                            .try_into()
                            .map_err(Self::Error::InvalidResponse)?;
                        // The items together are one reply, so they share a choice.
                        C::Choice(ResponseChoice {
                            index: 0,
                            output,
                            finish_reason: None,
                            native_finish_reason: None,
                            logprobs: None,
                        })
                    }
                    Pending::Usage => C::Usage(
                        self.json
                            .deserialize_current::<UsageWire<'_>>(source)?
                            .into(),
                    ),
                    Pending::Error => C::Error(ResponseError {
                        code: 500,
                        message: self
                            .json
                            .deserialize_current::<ErrorWire<'_>>(source)?
                            .message,
                        metadata: Some(self.json.view_current(source)?),
                    }),
                    Pending::Incomplete => {
                        let wire: IncompleteWire<'_> = self.json.deserialize_current(source)?;
                        C::IncompleteReason {
                            scope: ResponseScope::Response,
                            reason: wire.reason.map(|reason| reason.0).into(),
                        }
                    }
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
                        if self.failed_status || !self.output || !self.object {
                            return Err(Self::Error::InvalidResponse(
                                "expected a response with output",
                            ));
                        }
                        break C::Metadata((&self.metadata).try_into()?);
                    } else if self.items {
                        return Err(Self::Error::InvalidResponse(
                            "failed response has output messages",
                        ));
                    }
                    continue;
                }
                Step::Field => self.json.current(source)?,
                Step::Value(_) => unreachable!(),
            };
            match token {
                JsonToken::ArrayStart(Some("output")) => {
                    self.output = true;
                    self.json.capture(Pending::Output, true)?;
                }
                JsonToken::ObjectStart(Some("error")) => {
                    self.error = true;
                    self.json.capture(Pending::Error, false)?;
                }
                JsonToken::ObjectStart(Some("usage")) => {
                    self.json.capture(Pending::Usage, false)?;
                }
                JsonToken::ObjectStart(Some("incomplete_details")) => {
                    self.json.capture(Pending::Incomplete, false)?
                }
                JsonToken::ValueString(Some("object"), "response") => self.object = true,
                JsonToken::ValueString(Some("status"), status @ ("completed" | "incomplete")) => {
                    break C::CompletionStatus {
                        scope: ResponseScope::Response,
                        status: if status == "completed" {
                            CompletionStatus::Completed
                        } else {
                            CompletionStatus::Incomplete
                        },
                    };
                }
                JsonToken::ValueString(Some("status"), "failed") => self.failed_status = true,
                JsonToken::ValueString(Some("status"), _) => {
                    return Err(Self::Error::InvalidResponse("unsupported response status"));
                }
                JsonToken::ValueNull(Some(
                    "usage" | "error" | "service_tier" | "incomplete_details",
                )) => {}
                JsonToken::ValueString(Some("id"), value) if !value.is_empty() => {
                    self.metadata.push(F::Id, value)
                }
                JsonToken::ValueString(Some("model"), value) if !value.is_empty() => {
                    self.metadata.push(F::Model, value)
                }
                JsonToken::ValueString(Some("service_tier"), value) => {
                    self.metadata.push(F::Tier, value)
                }
                JsonToken::ValueNumber(Some("created_at"), value) if value.is_u64() => {
                    self.metadata.created = value.as_u64()
                }
                token
                    if matches!(
                        token.key(),
                        Some(
                            "id" | "model"
                                | "created_at"
                                | "status"
                                | "incomplete_details"
                                | "object"
                                | "output"
                                | "usage"
                                | "error"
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
            self.json.closed(),
            Self::Error::InvalidState,
            Self::Error::IncompleteResponse,
        )?;
        Ok(self.json.finish()?)
    }
}
use super::super::status::{IncompleteWire, is_hosted_item};

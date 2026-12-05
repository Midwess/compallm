use super::super::wire::{Error as ErrorWire, StopReason, Usage};
use super::component::Block;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::{JsonDecodeError, JsonToken};
use crate::llm::text::component::{ResponseMetadata, TextResponseComponent};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::text::decoder::{RetainedText, Step, TextResponseReader};
use std::ops::Range;

#[derive(Debug, thiserror::Error)]
pub enum AnthropicTextResponseDecodeError {
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
    #[error("invalid Anthropic response: {0}")]
    InvalidResponse(&'static str),
    #[error("incomplete Anthropic response")]
    IncompleteResponse,
    #[error("invalid Anthropic response decoder state")]
    InvalidState,
}

#[derive(Clone, Copy)]
enum Pending {
    Content,
    Usage,
    Error,
}

enum Ready {
    Value(Pending),
    Metadata,
    Stop,
    MissingStop,
}

#[derive(PartialEq, Eq)]
enum Kind {
    Message,
    Error,
}

pub struct AnthropicTextResponseDecoder {
    json: TextResponseReader<Pending>,
    kind: Option<Kind>,
    metadata_pending: bool,
    assistant: bool,
    has_content: bool,
    has_error: bool,
    text: RetainedText,
    id: Option<Range<usize>>,
    model: Option<Range<usize>>,
    stop_seen: bool,
    decode_state: DecodeState,
}

impl Default for AnthropicTextResponseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl AnthropicTextResponseDecoder {
    pub fn new() -> Self {
        Self {
            json: TextResponseReader::new(),
            kind: None,
            metadata_pending: false,
            assistant: false,
            has_content: false,
            has_error: false,
            text: RetainedText::default(),
            id: None,
            model: None,
            stop_seen: false,
            decode_state: DecodeState::default(),
        }
    }

    fn metadata(&self) -> Result<ResponseMetadata<&str>, AnthropicTextResponseDecodeError> {
        use AnthropicTextResponseDecodeError as E;
        Ok(ResponseMetadata {
            incomplete: None,
            id: &self.text[self.id.clone().ok_or(E::InvalidResponse("missing id"))?],
            model: &self.text[self
                .model
                .clone()
                .ok_or(E::InvalidResponse("missing model"))?],
            created: None,
            provider: None,
            system_fingerprint: None,
            service_tier: None,
        })
    }
}

impl Decoder for AnthropicTextResponseDecoder {
    type Component<'a> = TextResponseComponent<&'a str>;
    type Error = AnthropicTextResponseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use JsonToken as T;
        use TextResponseComponent as C;
        self.decode_state.begin(Self::Error::InvalidState)?;
        let (ready, source) = loop {
            if self.metadata_pending {
                self.metadata_pending = false;
                break (Ready::Metadata, &[][..]);
            }
            let (step, source) = self.json.advance(input, eof)?;
            if let Step::Value(pending) = step {
                break (Ready::Value(pending), source);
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
                    match self.kind {
                        Some(Kind::Message)
                            if self.assistant && self.has_content && !self.has_error =>
                        {
                            if !self.stop_seen {
                                self.metadata_pending = true;
                                break (Ready::MissingStop, source);
                            }
                            break (Ready::Metadata, source);
                        }
                        Some(Kind::Error) if self.has_error && !self.has_content => {}
                        _ => {
                            return Err(Self::Error::InvalidResponse(
                                "expected an assistant message or error",
                            ));
                        }
                    }
                    continue;
                }
                Step::Field => self.json.current(source)?,
                Step::Value(_) => unreachable!(),
            };
            match token {
                T::ArrayStart(Some("content")) => {
                    self.has_content = true;
                    self.json.capture(Pending::Content, true)?;
                }
                T::ObjectStart(Some(key @ ("usage" | "error"))) => {
                    let field = if key == "usage" {
                        Pending::Usage
                    } else {
                        self.has_error = true;
                        Pending::Error
                    };
                    self.json.capture(field, false)?;
                }
                T::ValueString(Some("type"), "message") => self.kind = Some(Kind::Message),
                T::ValueString(Some("type"), "error") => self.kind = Some(Kind::Error),
                T::ValueString(Some("role"), "assistant") => self.assistant = true,
                T::ValueString(Some("id"), value) if !value.is_empty() => {
                    self.id = Some(self.text.push(value))
                }
                T::ValueString(Some("model"), value) if !value.is_empty() => {
                    self.model = Some(self.text.push(value))
                }
                T::ValueString(Some("stop_reason"), _) | T::ValueNull(Some("stop_reason")) => {
                    self.stop_seen = true;
                    break (Ready::Stop, source);
                }
                T::ValueNull(Some("usage")) => {}
                token
                    if matches!(
                        token.key(),
                        Some(
                            "type"
                                | "role"
                                | "id"
                                | "model"
                                | "stop_reason"
                                | "content"
                                | "usage"
                                | "error"
                        )
                    ) =>
                {
                    return Err(Self::Error::InvalidResponse("invalid response field"));
                }
                T::ObjectStart(Some(_)) | T::ArrayStart(Some(_)) => self.json.skip_container(),
                _ => {}
            }
        };
        let component = match ready {
            Ready::Value(Pending::Usage) => C::Usage(
                self.json
                    .deserialize_current::<Usage>(source)?
                    .try_into()
                    .map_err(Self::Error::InvalidResponse)?,
            ),
            Ready::Value(Pending::Error) => C::Error(
                self.json
                    .deserialize_current::<ErrorWire<'_>>(source)?
                    .into(),
            ),
            Ready::Value(Pending::Content) => {
                let view = self
                    .json
                    .deserialize_current::<crate::json::JsonObjectView<'_>>(source)?
                    .0;
                if super::component::Block::is_hosted_tool_block(view) {
                    C::HostedToolBlock(view)
                } else {
                    self.json
                        .deserialize_current::<Block<'_>>(source)?
                        .try_into()
                        .map_err(Self::Error::InvalidResponse)?
                }
            }
            Ready::Metadata => C::Metadata(self.metadata()?),
            Ready::Stop => {
                let native = match self.json.current(source)? {
                    T::ValueString(_, value) => Some(value),
                    _ => None,
                };
                C::FinishReason {
                    scope: crate::llm::text::component::ResponseScope::Response,
                    normalized: native.map(StopReason::normalize),
                    native,
                }
            }
            Ready::MissingStop => C::FinishReason {
                scope: crate::llm::text::component::ResponseScope::Response,
                normalized: None,
                native: None,
            },
        };
        self.decode_state.succeeded();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.decode_state.finish(
            self.json.closed() && !self.metadata_pending,
            Self::Error::InvalidState,
            Self::Error::IncompleteResponse,
        )?;
        Ok(self.json.finish()?)
    }
}

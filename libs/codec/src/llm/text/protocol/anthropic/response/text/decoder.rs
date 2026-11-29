use super::super::wire::{Error as ErrorWire, StopReason, Usage};
use super::component::TextBlock;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::{JsonDecodeError, JsonToken};
use crate::llm::text::component::{
    Content, Message, ObjectMessage, ResponseChoice, ResponseMessage, ResponseMetadata, Role,
    TextResponseComponent,
};
use crate::llm::text::response::text::decoder::{RetainedText, Step, TextResponseReader};
use std::{cell::Cell, ops::Range};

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
    blocks: Vec<Range<usize>>,
    id: Option<Range<usize>>,
    model: Option<Range<usize>>,
    reason: Option<Range<usize>>,
    failed: Cell<bool>,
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
            blocks: Vec::with_capacity(16),
            id: None,
            model: None,
            reason: None,
            failed: Cell::new(false),
        }
    }

    fn metadata(&self) -> Result<ResponseMetadata<&str>, AnthropicTextResponseDecodeError> {
        use AnthropicTextResponseDecodeError as E;
        Ok(ResponseMetadata {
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

    fn choice(&self) -> TextResponseComponent<&str> {
        let content = match self.blocks.as_slice() {
            [] => None,
            [range] => Some(Content::Text(&self.text[range.clone()])),
            ranges => Some(Content::Array(
                ranges
                    .iter()
                    .map(|range| ObjectMessage::Text {
                        text: &self.text[range.clone()],
                    })
                    .collect(),
            )),
        };
        let native_finish_reason = self.reason.as_ref().map(|range| &self.text[range.clone()]);
        TextResponseComponent::Choice(ResponseChoice {
            index: 0,
            output: ResponseMessage {
                id: None,
                message: Message {
                    role: Role::Assistant,
                    content,
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning: None,
                    reasoning_content: None,
                    reasoning_details: None,
                },
                refusal: None,
            },
            finish_reason: native_finish_reason.map(StopReason::normalize),
            native_finish_reason,
            logprobs: None,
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
        if self.failed.replace(true) {
            return Err(Self::Error::InvalidState);
        }
        let component = loop {
            if self.metadata_pending {
                self.metadata_pending = false;
                break C::Metadata(self.metadata()?);
            }
            let (step, source) = self.json.advance(input, eof)?;
            if let Step::Value(pending) = step {
                if matches!(pending, Pending::Content) {
                    let block: TextBlock<'_> = self.json.deserialize_current(source)?;
                    let text = <&str>::try_from(block).map_err(Self::Error::InvalidResponse)?;
                    self.blocks.push(self.text.push(text));
                    continue;
                }
                break match pending {
                    Pending::Usage => C::Usage(
                        self.json
                            .deserialize_current::<Usage>(source)?
                            .try_into()
                            .map_err(Self::Error::InvalidResponse)?,
                    ),
                    Pending::Error => C::Error(
                        self.json
                            .deserialize_current::<ErrorWire<'_>>(source)?
                            .into(),
                    ),
                    Pending::Content => unreachable!(),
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
                    match self.kind {
                        Some(Kind::Message)
                            if self.assistant && self.has_content && !self.has_error =>
                        {
                            self.metadata()?;
                            self.metadata_pending = true;
                            break self.choice();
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
                T::ValueString(Some("stop_reason"), value) => {
                    self.reason = Some(self.text.push(value))
                }
                T::ValueNull(Some("stop_reason" | "usage")) => {}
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
        self.failed.set(false);
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed.get() {
            return Err(Self::Error::InvalidState);
        }
        if !self.json.closed() || self.metadata_pending {
            return Err(Self::Error::IncompleteResponse);
        }
        Ok(self.json.finish()?)
    }
}

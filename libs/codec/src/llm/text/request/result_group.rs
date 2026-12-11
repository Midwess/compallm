use super::encoder::{RequestEncodeError, TextRequestEncoder};
use crate::encoder::EncoderStatus;
use crate::json::JsonToken;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::llm::text) enum ResultGroup {
    #[default]
    Idle,
    Messages,
    Object,
    Role,
    Content,
    Result,
    Open,
    CloseArray,
    CloseObject,
}

impl ResultGroup {
    pub(in crate::llm::text) fn append<F: Copy + PartialEq>(
        &mut self,
        request: &mut TextRequestEncoder<F>,
        parts_key: &'static str,
        block: &impl serde::Serialize,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use ResultGroup as G;
        if matches!(*self, G::CloseArray | G::CloseObject)
            || (*self == G::Idle && request.field().is_some())
        {
            return Err(RequestEncodeError::InvalidState);
        }
        request.set_field(request.message_field())?;
        if *self == G::Idle {
            *self = G::Messages;
        } else if *self == G::Open {
            *self = G::Result;
        }
        let mut written = 0;
        loop {
            let next = match *self {
                G::Messages => G::Object,
                G::Object => G::Role,
                G::Role => G::Content,
                G::Content => G::Result,
                G::Result => G::Open,
                _ => return Err(RequestEncodeError::InvalidState),
            };
            let out = &mut output[written..];
            let status = match *self {
                G::Messages => request.prepare_messages(out),
                G::Object => request.encode_token(&mut JsonToken::ObjectStart(None), out),
                G::Role => {
                    request.encode_token(&mut JsonToken::ValueString(Some("role"), "user"), out)
                }
                G::Content => {
                    request.encode_token(&mut JsonToken::ArrayStart(Some(parts_key)), out)
                }
                G::Result => request.encode_value(None, block, out),
                _ => return Err(RequestEncodeError::InvalidState),
            }?;
            match status {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    *self = next;
                    if next == G::Open {
                        return Ok(EncoderStatus::ComponentFinished { written });
                    }
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        }
    }

    pub(in crate::llm::text) fn close<F: Copy + PartialEq>(
        &mut self,
        request: &mut TextRequestEncoder<F>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use ResultGroup as G;
        if *self == G::Open {
            request.set_field(request.message_field())?;
            *self = G::CloseArray;
        }
        let mut written = 0;
        while *self != G::Idle {
            let (mut token, next) = match *self {
                G::CloseArray => (JsonToken::ArrayEnd, G::CloseObject),
                G::CloseObject => (JsonToken::ObjectEnd, G::Idle),
                _ => return Err(RequestEncodeError::InvalidState),
            };
            match request.encode_token(&mut token, &mut output[written..])? {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    *self = next;
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
            if *self == G::Idle {
                request.clear_field();
            }
        }
        Ok(EncoderStatus::ComponentFinished { written })
    }
}

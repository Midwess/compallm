use super::super::super::request::{ReasoningDetailWire, ToolCallWire};
use crate::encoder::EncoderError;
use crate::json::JsonToken;
use crate::llm::text::component::{ResponseUsage, TextResponseComponent};
use crate::llm::text::response::text::encoder::{StringPart, TextResponseWriter};
use serde::Serialize;
use serde_with::ser::SerializeAsWrap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Tool,
    Reasoning,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Text => "content",
            Self::Tool => "tool_calls",
            Self::Reasoning => "reasoning_details",
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

#[derive(Default)]
pub(super) struct BlockChoice {
    header: usize,
    footer: usize,
    section: Option<Kind>,
    seen_sections: u8,
    pub(super) usage: Option<ResponseUsage>,
}

impl BlockChoice {
    fn open(
        &mut self,
        writer: &mut TextResponseWriter,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        if self.header == 4 {
            return Ok(true);
        }
        if !writer.prepare(Some(("choices", true)), output, written)? {
            return Ok(false);
        }
        loop {
            let done = match self.header {
                0 => writer.token(JsonToken::ObjectStart(None), output, written)?,
                1 => writer.value(Some("index"), &0, output, written)?,
                2 => writer.token(JsonToken::ObjectStart(Some("message")), output, written)?,
                3 => writer.value(Some("role"), &"assistant", output, written)?,
                _ => return Ok(true),
            };
            if !done {
                return Ok(false);
            }
            self.header += 1;
        }
    }

    fn close_section(
        &mut self,
        writer: &mut TextResponseWriter,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        let closed = match self.section {
            Some(Kind::Text) => writer.string(StringPart::Close, output, written)?,
            Some(_) => writer.token(JsonToken::ArrayEnd, output, written)?,
            None => true,
        };
        if closed {
            self.section = None;
        }
        Ok(closed)
    }

    pub(super) fn block<S: Serialize + AsRef<str>>(
        &mut self,
        component: &TextResponseComponent<S>,
        writer: &mut TextResponseWriter,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        use TextResponseComponent as C;
        let kind = match component {
            C::TextBlock(_) => Kind::Text,
            C::ToolCall(_) => Kind::Tool,
            C::ReasoningBlock(_) => Kind::Reasoning,
            _ => return Err(EncoderError::Unsupported("Anthropic Chat response block")),
        };
        if self.section != Some(kind) && self.seen_sections & kind.bit() != 0 {
            return Err(EncoderError::Unsupported(
                "interleaved Chat response blocks",
            ));
        }
        if !self.open(writer, output, written)? {
            return Ok(false);
        }
        if self.section != Some(kind) {
            if !self.close_section(writer, output, written)? {
                return Ok(false);
            }
            let opened = match kind {
                Kind::Text => writer.string(StringPart::Open(kind.key()), output, written)?,
                _ => writer.token(JsonToken::ArrayStart(Some(kind.key())), output, written)?,
            };
            if !opened {
                return Ok(false);
            }
            self.section = Some(kind);
            self.seen_sections |= kind.bit();
        }
        match component {
            C::TextBlock(text) => writer.string(StringPart::Text(text.as_ref()), output, written),
            C::ToolCall(call) => writer.value(
                None,
                &SerializeAsWrap::<_, ToolCallWire<S>>::new(call),
                output,
                written,
            ),
            C::ReasoningBlock(detail) => writer.value(
                None,
                &SerializeAsWrap::<_, ReasoningDetailWire<S>>::new(detail),
                output,
                written,
            ),
            _ => Err(EncoderError::InvalidState),
        }
    }

    pub(super) fn close(
        &mut self,
        writer: &mut TextResponseWriter,
        finish: (Option<&str>, Option<&str>),
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        if !self.open(writer, output, written)? || !self.close_section(writer, output, written)? {
            return Ok(false);
        }
        loop {
            let done = match self.footer {
                0 if self.seen_sections & Kind::Text.bit() == 0 => {
                    writer.token(JsonToken::ValueNull(Some("content")), output, written)?
                }
                1 | 4 => writer.token(JsonToken::ObjectEnd, output, written)?,
                2 => writer.value(Some("finish_reason"), &finish.0, output, written)?,
                3 if finish.1.is_some() => {
                    writer.value(Some("native_finish_reason"), &finish.1, output, written)?
                }
                0 | 3 => true,
                _ => return Ok(true),
            };
            if !done {
                return Ok(false);
            }
            self.footer += 1;
        }
    }
}

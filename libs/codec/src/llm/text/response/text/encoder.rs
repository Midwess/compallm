use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::json::{JsonEncoder, JsonToken};
use crate::llm::text::component::TextResponseComponent;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::llm::text) enum Field {
    Metadata,
    Choice,
    TextBlock,
    AnnotatedTextBlock,
    ToolCall,
    ReasoningBlock,
    StopReason,
    Usage,
    Error,
}

impl Field {
    pub(in crate::llm::text) fn of<S>(value: &TextResponseComponent<S>) -> Self {
        match value {
            TextResponseComponent::Metadata(_) => Self::Metadata,
            TextResponseComponent::Choice(_) => Self::Choice,
            TextResponseComponent::TextBlock(_) => Self::TextBlock,
            TextResponseComponent::AnnotatedTextBlock { .. } => Self::AnnotatedTextBlock,
            TextResponseComponent::ToolCall(_) => Self::ToolCall,
            TextResponseComponent::ReasoningBlock(_) => Self::ReasoningBlock,
            TextResponseComponent::StopReason { .. } => Self::StopReason,
            TextResponseComponent::Usage(_) => Self::Usage,
            TextResponseComponent::Error(_) => Self::Error,
        }
    }
}

#[derive(Default, PartialEq, Eq)]
enum Array {
    #[default]
    Missing,
    Open,
    Closed,
}

#[derive(Default)]
pub(in crate::llm::text) struct TextResponseWriter {
    json: JsonEncoder,
    array: Array,
    started: bool,
    closed: bool,
    finalizing: bool,
    finished: bool,
    failed: bool,
}

impl TextResponseWriter {
    pub(in crate::llm::text) fn failed(&self) -> bool {
        self.failed
    }
    pub(in crate::llm::text) fn finalizing(&self) -> bool {
        self.finalizing
    }
    pub(in crate::llm::text) fn started(&self) -> bool {
        self.started
    }
    pub(in crate::llm::text) fn can_append(&self) -> bool {
        self.array != Array::Closed
    }

    pub(in crate::llm::text) fn prepare(
        &mut self,
        array: Option<(&'static str, bool)>,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        if !self.started {
            if !self.token(JsonToken::ObjectStart(None), output, written)? {
                return Ok(false);
            }
            self.started = true;
        }
        match array {
            Some((key, true)) if self.array == Array::Missing => {
                if !self.token(JsonToken::ArrayStart(Some(key)), output, written)? {
                    return Ok(false);
                }
                self.array = Array::Open;
            }
            Some((_, false)) => return self.close_array(output, written),
            _ => {}
        }
        Ok(true)
    }

    pub(in crate::llm::text) fn value(
        &mut self,
        key: Option<&str>,
        value: &impl Serialize,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        let status = self
            .json
            .serialize_next(key, value, &mut output[*written..])
            .inspect_err(|_| self.failed = true)?;
        Self::advance(status, written)
    }

    fn token(
        &mut self,
        mut token: JsonToken<'_>,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        let status = self
            .json
            .next(Some(&mut token), &mut output[*written..])
            .inspect_err(|_| self.failed = true)?;
        Self::advance(status, written)
    }

    fn advance(status: EncoderStatus, written: &mut usize) -> Result<bool, EncoderError> {
        match status {
            EncoderStatus::NeedOutput { written: count } => {
                *written += count;
                Ok(false)
            }
            EncoderStatus::ComponentFinished { written: count } => {
                *written += count;
                Ok(true)
            }
            EncoderStatus::Finished { .. } => Err(EncoderError::InvalidState),
        }
    }

    fn close_array(
        &mut self,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        if self.array == Array::Open {
            if !self.token(JsonToken::ArrayEnd, output, written)? {
                return Ok(false);
            }
            self.array = Array::Closed;
        }
        Ok(true)
    }

    pub(in crate::llm::text) fn finalize(
        &mut self,
        empty_array: Option<&str>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        if self.finished {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        self.finalizing = true;
        let mut written = 0;
        if self.array == Array::Missing
            && let Some(key) = empty_array
        {
            if !self.value(Some(key), &[(); 0], output, &mut written)? {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.array = Array::Closed;
        }
        if !self.closed {
            if !self.close_array(output, &mut written)?
                || !self.token(JsonToken::ObjectEnd, output, &mut written)?
            {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.closed = true;
        }
        self.json
            .next(None, &mut output[written..])
            .inspect_err(|_| self.failed = true)?;
        self.finished = true;
        Ok(EncoderStatus::Finished { written })
    }

    pub(in crate::llm::text) fn finish(self) -> Result<(), EncoderError> {
        if self.failed {
            return Err(EncoderError::InvalidState);
        }
        if !self.finished {
            return Err(EncoderError::IncompleteInput);
        }
        Ok(self.json.finish()?)
    }
}

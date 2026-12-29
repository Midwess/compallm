use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::json::{JsonEncoder, JsonToken};
use crate::llm::text::component::TextResponseComponent;
use serde::Serialize;

pub(in crate::llm::text) struct ChoiceFinish {
    pub index: Option<u32>,
    normalized: String,
    native: String,
    has_normalized: bool,
    has_native: bool,
}

impl Default for ChoiceFinish {
    fn default() -> Self {
        Self {
            index: None,
            normalized: String::from_utf8(vec![0; 4096]).expect("ASCII"),
            native: String::from_utf8(vec![0; 4096]).expect("ASCII"),
            has_normalized: false,
            has_native: false,
        }
    }
}

impl ChoiceFinish {
    pub fn store(
        &mut self,
        index: u32,
        normalized: Option<&str>,
        native: Option<&str>,
    ) -> Result<EncoderStatus, EncoderError> {
        if self.index.is_some() {
            return Err(EncoderError::InvalidInput("duplicate choice finish reason"));
        }
        self.index = Some(index);
        self.has_normalized = normalized.is_some();
        self.has_native = native.is_some();
        self.normalized.clear();
        self.native.clear();
        self.normalized.push_str(normalized.unwrap_or_default());
        self.native.push_str(native.unwrap_or_default());
        Ok(EncoderStatus::ComponentFinished { written: 0 })
    }

    pub fn reasons(&self, index: u32) -> Result<(Option<&str>, Option<&str>), EncoderError> {
        if self.index.is_some_and(|pending| pending != index) {
            return Err(EncoderError::InvalidInput(
                "finish reason belongs to another choice",
            ));
        }
        Ok((
            self.has_normalized.then_some(self.normalized.as_str()),
            self.has_native.then_some(self.native.as_str()),
        ))
    }

    pub fn clear(&mut self) {
        self.index = None;
        self.has_normalized = false;
        self.has_native = false;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::llm::text) enum Field {
    Metadata,
    Choice,
    TextBlock,
    AnnotatedTextBlock,
    ToolCall,
    HostedToolBlock,
    ReasoningBlock,
    StopReason,
    CompletionStatus,
    IncompleteReason,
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
            TextResponseComponent::HostedToolBlock(_) => Self::HostedToolBlock,
            TextResponseComponent::ToolCall(_) => Self::ToolCall,
            TextResponseComponent::ReasoningBlock(_) => Self::ReasoningBlock,
            TextResponseComponent::StopReason { .. }
            | TextResponseComponent::FinishReason { .. } => Self::StopReason,
            TextResponseComponent::CompletionStatus { .. } => Self::CompletionStatus,
            TextResponseComponent::IncompleteReason { .. } => Self::IncompleteReason,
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

pub(in crate::llm::text) enum StringPart<'a> {
    Open(&'a str),
    Text(&'a str),
    Close,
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

    pub(in crate::llm::text) fn token(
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

    pub(in crate::llm::text) fn string(
        &mut self,
        part: StringPart<'_>,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        let output = &mut output[*written..];
        let status = match part {
            StringPart::Open(key) => self.json.open_string(key, output),
            StringPart::Text(text) => self.json.append_string(text, output),
            StringPart::Close => self.json.close_string(output),
        }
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

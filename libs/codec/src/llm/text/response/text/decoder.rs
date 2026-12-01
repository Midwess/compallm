use crate::decoder::DecoderStatus;
use crate::json::{JsonContainer, JsonDecodeError, JsonDecoder, JsonToken, JsonView};
use crate::llm::text::response::skip_nested;
use serde::Deserialize;
use std::ops::{Index, Range};

pub(in crate::llm::text) enum Step<F> {
    Field,
    Value(F),
    Closed,
    NeedInput,
    Finished,
}

pub(in crate::llm::text) struct TextResponseReader<F> {
    json: JsonContainer,
    pending: Option<(F, bool)>,
    skip_depth: usize,
    started: bool,
    closed: bool,
}

impl<F: Copy> TextResponseReader<F> {
    pub(in crate::llm::text) fn reset(&mut self) {
        self.json.reset_document();
        self.pending = None;
        self.skip_depth = 0;
        self.started = false;
        self.closed = false;
    }

    pub(in crate::llm::text) fn new() -> Self {
        Self {
            json: JsonContainer::new(JsonDecoder::new()),
            pending: None,
            skip_depth: 0,
            started: false,
            closed: false,
        }
    }

    pub(in crate::llm::text) fn advance<'a>(
        &mut self,
        input: &mut &'a [u8],
        eof: bool,
    ) -> Result<(Step<F>, &'a [u8]), JsonDecodeError> {
        loop {
            let source = *input;
            if let Some((field, array)) = self.pending {
                match self.json.advance_value(input, eof)? {
                    DecoderStatus::NeedInput => return Ok((Step::NeedInput, source)),
                    DecoderStatus::Finished if array => {
                        self.pending = None;
                        continue;
                    }
                    DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                    DecoderStatus::Component(()) => {
                        if !array {
                            self.pending = None;
                        }
                        return Ok((Step::Value(field), source));
                    }
                }
            }
            match self.json.advance(input, eof)? {
                DecoderStatus::NeedInput => return Ok((Step::NeedInput, source)),
                DecoderStatus::Finished => return Ok((Step::Finished, source)),
                DecoderStatus::Component(()) => {}
            }
            let token = self.json.current(source)?;
            if skip_nested(&mut self.skip_depth, &token) {
                continue;
            }
            match token {
                JsonToken::ObjectStart(None) if !self.started => self.started = true,
                _ if !self.started || self.closed => return Err(JsonDecodeError::InvalidToken),
                JsonToken::ObjectEnd => {
                    self.closed = true;
                    return Ok((Step::Closed, source));
                }
                _ => return Ok((Step::Field, source)),
            }
        }
    }

    pub(in crate::llm::text) fn capture(
        &mut self,
        field: F,
        array: bool,
    ) -> Result<(), JsonDecodeError> {
        if array {
            self.json.enter()?;
        } else {
            self.json.enter_value()?;
        }
        self.pending = Some((field, array));
        Ok(())
    }

    pub(in crate::llm::text) fn skip_container(&mut self) {
        self.skip_depth = 1;
    }
    pub(in crate::llm::text) fn closed(&self) -> bool {
        self.closed
    }

    pub(in crate::llm::text) fn current<'a>(
        &'a self,
        source: &'a [u8],
    ) -> Result<JsonToken<'a>, JsonDecodeError> {
        self.json.current(source)
    }

    pub(in crate::llm::text) fn deserialize_current<'a, T: Deserialize<'a>>(
        &'a self,
        source: &'a [u8],
    ) -> Result<T, JsonDecodeError> {
        self.json.deserialize_current(source)
    }

    pub(in crate::llm::text) fn view_current<'a>(
        &'a self,
        source: &'a [u8],
    ) -> Result<JsonView<&'a str>, JsonDecodeError> {
        self.json.view_current(source)
    }

    pub(in crate::llm::text) fn finish(self) -> Result<(), JsonDecodeError> {
        self.json.finish()
    }
}

pub(in crate::llm::text) struct RetainedText(String);

impl Default for RetainedText {
    fn default() -> Self {
        Self(String::with_capacity(4096))
    }
}

impl RetainedText {
    pub(in crate::llm::text) fn clear(&mut self) {
        self.0.clear();
    }

    pub(in crate::llm::text) fn push(&mut self, value: &str) -> Range<usize> {
        let start = self.0.len();
        self.0.push_str(value);
        start..self.0.len()
    }
}

impl Index<Range<usize>> for RetainedText {
    type Output = str;

    fn index(&self, range: Range<usize>) -> &Self::Output {
        &self.0[range]
    }
}

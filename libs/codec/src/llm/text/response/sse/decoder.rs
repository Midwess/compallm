#[derive(Debug, thiserror::Error)]
pub(in crate::llm::text) enum SseFrameError {
    #[error("SSE line or data payload exceeds 1 MiB")]
    EventTooLarge,
}

pub(in crate::llm::text) struct SseEvent<'a> {
    pub data: &'a [u8],
    pub name: Option<&'a [u8]>,
}

enum Payload {
    Input(std::ops::Range<usize>),
    Buffered,
}

pub(in crate::llm::text) struct Frame<'a> {
    source: &'a [u8],
    payload: Payload,
}

#[derive(Default)]
pub(in crate::llm::text) struct SseResponseReader {
    sse: SseDecoder,
    json: JsonDecoder,
}

impl SseResponseReader {
    pub(in crate::llm::text) fn advance<'a>(
        &mut self,
        input: &mut &'a [u8],
    ) -> Result<Option<Frame<'a>>, SseFrameError> {
        let source = *input;
        Ok(self
            .sse
            .advance(input)?
            .map(|payload| Frame { source, payload }))
    }

    pub(in crate::llm::text) fn current<'a>(&'a self, frame: &Frame<'a>) -> SseEvent<'a> {
        self.sse.current(frame.source, &frame.payload)
    }

    pub(in crate::llm::text) fn prepare(
        &mut self,
        frame: &Frame<'_>,
    ) -> Result<(), JsonDecodeError> {
        self.json
            .advance_document(self.sse.current(frame.source, &frame.payload).data)
    }

    pub(in crate::llm::text) fn deserialize<'a, T: Deserialize<'a>>(
        &'a self,
        frame: &Frame<'a>,
    ) -> Result<T, JsonDecodeError> {
        self.json.deserialize_current(self.current(frame).data)
    }
}

struct SseDecoder {
    line: Vec<u8>,
    data: Vec<u8>,
    event: Vec<u8>,
    has_data: bool,
    dispatched: bool,
    skip_lf: bool,
    first_line: bool,
}

impl Default for SseDecoder {
    fn default() -> Self {
        Self {
            line: Vec::with_capacity(4096),
            data: Vec::with_capacity(4096),
            event: Vec::with_capacity(4096),
            has_data: false,
            dispatched: false,
            skip_lf: false,
            first_line: true,
        }
    }
}

impl SseDecoder {
    const MAX_EVENT_BYTES: usize = 1024 * 1024;

    fn advance(&mut self, input: &mut &[u8]) -> Result<Option<Payload>, SseFrameError> {
        let source_len = input.len();
        if self.dispatched {
            self.data.clear();
            self.event.clear();
            self.dispatched = false;
        }
        while !input.is_empty() {
            if std::mem::take(&mut self.skip_lf) && input.starts_with(b"\n") {
                *input = &input[1..];
            }
            let Some(end) = input.iter().position(|&byte| matches!(byte, b'\r' | b'\n')) else {
                Self::append(&mut self.line, input)?;
                *input = &[];
                break;
            };
            let line_offset = source_len - input.len();
            let (part, rest) = input.split_at(end);
            if part.len() > Self::MAX_EVENT_BYTES {
                return Err(SseFrameError::EventTooLarge);
            }
            (self.skip_lf, *input) = Self::consume_ending(rest);
            let line = if self.line.is_empty() {
                part
            } else {
                Self::append(&mut self.line, part)?;
                &self.line
            };
            let line = if std::mem::take(&mut self.first_line) {
                line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)
            } else {
                line
            };
            if line.is_empty() {
                self.line.clear();
                if std::mem::take(&mut self.has_data) {
                    self.dispatched = true;
                    return Ok(Some(Payload::Buffered));
                }
                self.event.clear();
                continue;
            }
            let (field, value) = Self::field(line);
            if field == b"data" {
                if !self.has_data
                    && self.line.is_empty()
                    && !self.skip_lf
                    && matches!(input.first(), Some(b'\r' | b'\n'))
                {
                    (self.skip_lf, *input) = Self::consume_ending(input);
                    self.dispatched = true;
                    let end = line_offset + part.len();
                    return Ok(Some(Payload::Input(end - value.len()..end)));
                }
                if self.has_data {
                    Self::append(&mut self.data, b"\n")?;
                }
                Self::append(&mut self.data, value)?;
                self.has_data = true;
            } else if field == b"event" {
                self.event.clear();
                Self::append(&mut self.event, value)?;
            }
            self.line.clear();
        }
        Ok(None)
    }
    fn current<'a>(&'a self, source: &'a [u8], payload: &Payload) -> SseEvent<'a> {
        let data = match payload {
            Payload::Input(range) => &source[range.clone()],
            Payload::Buffered => &self.data,
        };
        SseEvent {
            data,
            name: (!self.event.is_empty()).then_some(&self.event),
        }
    }

    fn append(buffer: &mut Vec<u8>, bytes: &[u8]) -> Result<(), SseFrameError> {
        if bytes.len() > Self::MAX_EVENT_BYTES - buffer.len() {
            return Err(SseFrameError::EventTooLarge);
        }
        buffer.extend_from_slice(bytes);
        Ok(())
    }

    fn field(line: &[u8]) -> (&[u8], &[u8]) {
        let Some(colon) = line.iter().position(|&byte| byte == b':') else {
            return (line, &[]);
        };
        let value = &line[colon + 1..];
        (&line[..colon], value.strip_prefix(b" ").unwrap_or(value))
    }

    fn consume_ending(input: &[u8]) -> (bool, &[u8]) {
        match input {
            [b'\r', b'\n', rest @ ..] => (false, rest),
            [b'\r'] => (true, &[]),
            [_, rest @ ..] => (false, rest),
            [] => unreachable!(),
        }
    }
}
use crate::json::{JsonDecodeError, JsonDecoder};
use serde::Deserialize;

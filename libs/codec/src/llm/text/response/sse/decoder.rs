#[derive(Debug, thiserror::Error)]
pub(in crate::llm::text) enum SseFrameError {
    #[error("SSE header line exceeds 8 MiB")]
    EventTooLarge,
    #[error("invalid skipped SSE JSON value")]
    InvalidProjection,
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
}

pub(in crate::llm::text) struct SseEvent<'a> {
    pub data: &'a [u8],
    pub name: Option<&'a [u8]>,
}

enum Payload {
    Input(std::ops::Range<usize>),
    Streamed,
}

pub(in crate::llm::text) struct Frame<'a> {
    source: &'a [u8],
    payload: Payload,
}

impl Frame<'_> {
    pub(in crate::llm::text) fn streamed(&self) -> bool {
        matches!(self.payload, Payload::Streamed)
    }
}

pub(in crate::llm::text) struct SseFramer {
    line: Vec<u8>,
    event: Vec<u8>,
    has_data: bool,
    dispatched: bool,
    skip_lf: bool,
    first_line: bool,
    data_line: bool,
    skip_space: bool,
}

impl Default for SseFramer {
    fn default() -> Self {
        Self {
            line: Vec::with_capacity(4096),
            event: Vec::with_capacity(4096),
            has_data: false,
            dispatched: false,
            skip_lf: false,
            first_line: true,
            data_line: false,
            skip_space: false,
        }
    }
}

impl SseFramer {
    pub(in crate::llm::text) fn has_pending_data(&self) -> bool {
        self.has_data
    }

    pub(in crate::llm::text) fn at_event_boundary(&self) -> bool {
        !self.has_data && !self.data_line && self.line.is_empty() && self.event.is_empty()
    }

    const MAX_HEADER_BYTES: usize = 8 * 1024 * 1024;
    const MAX_BORROWED_PAYLOAD_BYTES: usize = 1024 * 1024;

    pub(in crate::llm::text) fn advance_fragmented<'a>(
        &mut self,
        input: &mut &'a [u8],
        borrow_contiguous: bool,
        consume: impl FnMut(&[u8]) -> Result<(), SseFrameError>,
    ) -> Result<Option<Frame<'a>>, SseFrameError> {
        let source = *input;
        Ok(self
            .advance_with(input, borrow_contiguous, consume)?
            .map(|payload| Frame { source, payload }))
    }

    pub(in crate::llm::text) fn current<'a>(&'a self, frame: &Frame<'a>) -> SseEvent<'a> {
        let data = match &frame.payload {
            Payload::Input(range) => &frame.source[range.clone()],
            Payload::Streamed => &[],
        };
        SseEvent {
            data,
            name: (!self.event.is_empty()).then_some(&self.event),
        }
    }

    fn advance_with(
        &mut self,
        input: &mut &[u8],
        borrow_contiguous: bool,
        mut consume: impl FnMut(&[u8]) -> Result<(), SseFrameError>,
    ) -> Result<Option<Payload>, SseFrameError> {
        let source_len = input.len();
        if self.dispatched {
            self.event.clear();
            self.dispatched = false;
        }
        while !input.is_empty() {
            if std::mem::take(&mut self.skip_lf) && input.starts_with(b"\n") {
                *input = &input[1..];
            }
            const BOM: &[u8] = b"\xef\xbb\xbf";
            if self.first_line && BOM.starts_with(&self.line) {
                while let Some(&byte) = input.first() {
                    if BOM.get(self.line.len()) != Some(&byte) {
                        break;
                    }
                    self.line.push(byte);
                    *input = &input[1..];
                }
                if self.line == BOM {
                    self.line.clear();
                    self.first_line = false;
                } else if input.is_empty() {
                    break;
                }
            }
            if borrow_contiguous && !self.has_data && self.line.is_empty() {
                let line = if self.first_line {
                    input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input)
                } else {
                    *input
                };
                if let Some(after_prefix) = line.strip_prefix(b"data:")
                    && let Some(end) = after_prefix
                        .iter()
                        .position(|&byte| matches!(byte, b'\r' | b'\n'))
                {
                    let (value, rest) = after_prefix.split_at(end);
                    let (split_cr, next) = Self::consume_ending(rest);
                    if end <= Self::MAX_BORROWED_PAYLOAD_BYTES
                        && !split_cr
                        && matches!(next.first(), Some(b'\r' | b'\n'))
                    {
                        let value = value.strip_prefix(b" ").unwrap_or(value);
                        let end =
                            source_len - input.len() + (input.len() - after_prefix.len()) + end;
                        (self.skip_lf, *input) = Self::consume_ending(next);
                        self.first_line = false;
                        self.dispatched = true;
                        return Ok(Some(Payload::Input(end - value.len()..end)));
                    }
                }
            }
            if !self.data_line && b"data:".starts_with(&self.line) {
                while let Some(&byte) = input.first() {
                    if self.line.len() == 5 || b"data:"[self.line.len()] != byte {
                        break;
                    }
                    self.line.push(byte);
                    *input = &input[1..];
                }
                if self.line == b"data:" {
                    self.line.clear();
                    self.data_line = true;
                    self.skip_space = true;
                    self.first_line = false;
                    if self.has_data {
                        consume(b"\n")?;
                    }
                    self.has_data = true;
                } else if input.is_empty() {
                    break;
                }
            }
            if self.data_line {
                if input.is_empty() {
                    break;
                }
                if std::mem::take(&mut self.skip_space) && input.starts_with(b" ") {
                    *input = &input[1..];
                }
                let end = input.iter().position(|&byte| matches!(byte, b'\r' | b'\n'));
                let (part, rest) = input.split_at(end.unwrap_or(input.len()));
                consume(part)?;
                *input = rest;
                if end.is_some() {
                    (self.skip_lf, *input) = Self::consume_ending(input);
                    self.data_line = false;
                }
                continue;
            }
            let Some(end) = input.iter().position(|&byte| matches!(byte, b'\r' | b'\n')) else {
                Self::append(&mut self.line, input)?;
                *input = &[];
                break;
            };
            let (part, rest) = input.split_at(end);
            if part.len() > Self::MAX_HEADER_BYTES {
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
                    return Ok(Some(Payload::Streamed));
                }
                self.event.clear();
                continue;
            }
            let (field, value) = Self::field(line);
            if field == b"data" {
                if self.has_data {
                    consume(b"\n")?;
                }
                consume(value)?;
                self.has_data = true;
            } else if field == b"event" {
                self.event.clear();
                Self::append(&mut self.event, value)?;
            }
            self.line.clear();
        }
        Ok(None)
    }
    fn append(buffer: &mut Vec<u8>, bytes: &[u8]) -> Result<(), SseFrameError> {
        if bytes.len() > Self::MAX_HEADER_BYTES - buffer.len() {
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
use crate::json::JsonDecodeError;

use crate::llm::text::response::sse::decoder::SseFrameError;

#[derive(Default)]
struct StringState {
    open: bool,
    escaped: bool,
    hex: u8,
}

impl StringState {
    fn advance(&mut self, byte: u8) -> Result<(), SseFrameError> {
        if !self.open {
            self.open = byte == b'"';
        } else if byte < 0x20 {
            return Err(SseFrameError::InvalidProjection);
        } else if self.hex != 0 {
            if !byte.is_ascii_hexdigit() {
                return Err(SseFrameError::InvalidProjection);
            }
            self.hex -= 1;
        } else if std::mem::take(&mut self.escaped) {
            if !matches!(
                byte,
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' | b'u'
            ) {
                return Err(SseFrameError::InvalidProjection);
            }
            if byte == b'u' {
                self.hex = 4;
            }
        } else {
            self.escaped = byte == b'\\';
            self.open = byte != b'"';
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
enum Key {
    #[default]
    Other,
    Response,
    Output,
}

impl Key {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Other => b"",
            Self::Response => b"response",
            Self::Output => b"output",
        }
    }
}

pub(super) struct CompletionProjection {
    depth: usize,
    response: bool,
    previous: u8,
    key: Key,
    matched: usize,
    value: Key,
    string: StringState,
    skip_stack: [u8; 64],
    skip_depth: usize,
}

impl Default for CompletionProjection {
    fn default() -> Self {
        Self {
            depth: 0,
            response: false,
            previous: 0,
            key: Key::Other,
            matched: 0,
            value: Key::Other,
            string: StringState::default(),
            skip_stack: [0; 64],
            skip_depth: 0,
        }
    }
}

impl CompletionProjection {
    pub(super) fn push(
        &mut self,
        input: &[u8],
        mut consume: impl FnMut(&[u8]) -> Result<(), SseFrameError>,
    ) -> Result<(), SseFrameError> {
        let mut retained = 0;
        for (index, &byte) in input.iter().enumerate() {
            if self.skip_depth != 0 {
                self.skip(byte)?;
                retained = index + 1;
                continue;
            }
            if self.string.open {
                if byte != b'"' || self.string.escaped {
                    if self.key.bytes().get(self.matched) == Some(&byte) {
                        self.matched += 1;
                    } else {
                        self.key = Key::Other;
                    }
                }
                self.string.advance(byte)?;
                if !self.string.open {
                    if self.matched != self.key.bytes().len() {
                        self.key = Key::Other;
                    }
                    self.previous = b'"';
                }
                continue;
            }
            if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                continue;
            }
            match (std::mem::take(&mut self.value), byte) {
                (Key::Output, b'[') => {
                    consume(&input[retained..index])?;
                    consume(b"[]")?;
                    self.skip_stack[0] = b']';
                    self.skip_depth = 1;
                    self.previous = b']';
                    retained = index + 1;
                    continue;
                }
                (Key::Response, b'{') => self.response = true,
                _ => {}
            }
            match byte {
                b'"' => {
                    self.key = match (self.depth, self.response, self.previous) {
                        (1, _, b'{' | b',') => Key::Response,
                        (2, true, b'{' | b',') => Key::Output,
                        _ => Key::Other,
                    };
                    self.matched = 0;
                    self.string.advance(byte)?;
                }
                b':' => self.value = std::mem::take(&mut self.key),
                b'{' | b'[' => self.depth += 1,
                b'}' | b']' => {
                    self.depth = self.depth.saturating_sub(1);
                    if self.depth < 2 {
                        self.response = false;
                    }
                }
                _ => {}
            }
            self.previous = byte;
        }
        consume(&input[retained..])
    }

    fn skip(&mut self, byte: u8) -> Result<(), SseFrameError> {
        if self.string.open || byte == b'"' {
            return self.string.advance(byte);
        }
        match byte {
            b'{' | b'[' => {
                let closing = self
                    .skip_stack
                    .get_mut(self.skip_depth)
                    .ok_or(SseFrameError::InvalidProjection)?;
                *closing = if byte == b'{' { b'}' } else { b']' };
                self.skip_depth += 1;
            }
            b'}' | b']' => {
                self.skip_depth -= 1;
                if self.skip_stack[self.skip_depth] != byte {
                    return Err(SseFrameError::InvalidProjection);
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn finish(&self) -> Result<(), SseFrameError> {
        if self.skip_depth != 0 || self.string.open {
            return Err(SseFrameError::InvalidProjection);
        }
        Ok(())
    }
}

use super::{JsonDecodeError, JsonToken};

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum JsonState {
    #[default]
    Idle,
    String {
        escaped: bool,
    },
    Scalar,
    Finished,
    Failed,
}

#[derive(Debug)]
pub(super) struct ParseState {
    bytes: Vec<u8>,
    pub(super) capture: super::capture::Capture,
    pub(super) depth: usize,
    pub(super) active: bool,
}

impl Default for ParseState {
    fn default() -> Self {
        let bytes = 4096;
        Self {
            bytes: Vec::with_capacity(bytes),
            capture: super::capture::Capture::default(),
            depth: 0,
            active: false,
        }
    }
}

impl ParseState {
    pub(super) fn push(
        &mut self,
        token: JsonToken<'_>,
        end: usize,
        input: &[u8],
        offset: usize,
    ) -> Result<bool, JsonDecodeError> {
        let start = if matches!(token, JsonToken::ObjectStart(_) | JsonToken::ArrayStart(_)) {
            end.checked_sub(1).ok_or(JsonDecodeError::InvalidState)?
        } else {
            0
        };
        let nested = self.depth > 0;
        match &token {
            JsonToken::ObjectStart(_) | JsonToken::ArrayStart(_) => self.depth += 1,
            JsonToken::ObjectEnd | JsonToken::ArrayEnd => {
                self.depth = self
                    .depth
                    .checked_sub(1)
                    .ok_or(JsonDecodeError::InvalidState)?;
            }
            _ => {}
        }
        self.capture.push(token, start..end, nested, input, offset);
        Ok(self.depth == 0)
    }

    pub(super) fn buffer(&mut self, bytes: &[u8]) {
        #[cfg(feature = "copy-profile")]
        super::copy_profile::record(bytes.len());
        self.bytes.extend_from_slice(bytes);
    }

    pub(super) fn seed_container(&mut self, delimiter: u8) {
        self.bytes.push(delimiter);
    }

    pub(super) fn unseed_container(&mut self, opening: u8) -> bool {
        if !self.active || self.bytes != [opening] {
            return false;
        }
        self.bytes.clear();
        true
    }

    /// Discards a capture that ended without a value.
    pub(super) fn discard(&mut self) {
        self.bytes.clear();
        self.capture.clear();
        self.depth = 0;
        self.active = false;
    }

    pub(super) fn reset(&mut self) {
        self.bytes.clear();
        self.capture.clear();
    }

    pub(super) fn complete_capture(&mut self, bytes: &[u8]) {
        if !self.bytes.is_empty() {
            self.buffer(bytes);
        }
        self.active = false;
    }

    pub(super) fn deserialize_seed<'de, S: serde::de::DeserializeSeed<'de>>(
        &'de self,
        bytes: &'de [u8],
        inner: &mut super::decoder::JsonParser,
        seed: S,
    ) -> Result<S::Value, JsonDecodeError> {
        let source = if self.bytes.is_empty() {
            bytes
        } else {
            &self.bytes
        };
        let source = std::str::from_utf8(source).map_err(|_| JsonDecodeError::InvalidToken)?;
        self.capture
            .deserialize_seed(source, inner, seed)
            .map_err(JsonDecodeError::Deserialize)
    }

    pub(super) fn captured_bytes(&self) -> usize {
        self.bytes.len()
    }

    pub(super) fn source<'a>(&'a self, input: &'a [u8]) -> Result<&'a str, JsonDecodeError> {
        let bytes = if self.bytes.is_empty() {
            input
        } else {
            &self.bytes
        };
        std::str::from_utf8(bytes).map_err(|_| JsonDecodeError::InvalidState)
    }
}

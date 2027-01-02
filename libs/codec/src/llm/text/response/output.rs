use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use serde::Serialize;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Ready,
    /// A component is encoded, and its bytes are still being copied out.
    Component,
    Ending,
    Finished,
    Failed,
}

/// Encoded bytes that wait for space in the caller's buffer.
#[derive(Default)]
pub(in crate::llm::text) struct Output {
    bytes: Vec<u8>,
    sent: usize,
    phase: Phase,
}

impl Output {
    /// Writes one server-sent event.
    pub(in crate::llm::text) fn event(
        &mut self,
        name: Option<&str>,
        value: &impl Serialize,
    ) -> Result<(), EncoderError> {
        if let Some(name) = name {
            self.bytes.extend_from_slice(b"event: ");
            self.bytes.extend_from_slice(name.as_bytes());
            self.bytes.push(b'\n');
        }
        self.bytes.extend_from_slice(b"data: ");
        let start = self.bytes.len();
        self.json(value)?;
        // Raw JSON views can contain line breaks outside strings.
        for byte in &mut self.bytes[start..] {
            if matches!(*byte, b'\r' | b'\n') {
                *byte = b' ';
            }
        }
        self.raw(b"\n\n");
        Ok(())
    }

    pub(in crate::llm::text) fn json(
        &mut self,
        value: &impl Serialize,
    ) -> Result<(), EncoderError> {
        serde_json::to_writer(&mut self.bytes, value)
            .map_err(|_| EncoderError::InvalidInput("JSON value serialization failed"))
    }

    pub(in crate::llm::text) fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// Returns whether the component, or the ending, still has to be encoded.
    fn begin(&mut self, ending: bool) -> Result<bool, EncoderError> {
        match (self.phase, ending) {
            (Phase::Ready, _) => {
                self.phase = if ending {
                    Phase::Ending
                } else {
                    Phase::Component
                };
                Ok(true)
            }
            (Phase::Component, false) | (Phase::Ending | Phase::Finished, true) => Ok(false),
            _ => Err(EncoderError::InvalidState),
        }
    }

    fn drain(&mut self, output: &mut [u8]) -> EncoderStatus {
        let pending = &self.bytes[self.sent..];
        let written = pending.len().min(output.len());
        output[..written].copy_from_slice(&pending[..written]);
        self.sent += written;
        if self.sent != self.bytes.len() {
            return EncoderStatus::NeedOutput { written };
        }
        self.bytes.clear();
        self.sent = 0;
        if self.phase == Phase::Component {
            self.phase = Phase::Ready;
            EncoderStatus::ComponentFinished { written }
        } else {
            self.phase = Phase::Finished;
            EncoderStatus::Finished { written }
        }
    }

    fn finish(&self) -> Result<(), EncoderError> {
        match self.phase {
            Phase::Finished => Ok(()),
            Phase::Failed => Err(EncoderError::InvalidState),
            _ => Err(EncoderError::IncompleteInput),
        }
    }
}

/// An encoder that encodes each component once into its [`Output`].
pub(in crate::llm::text) trait BufferedEncoder<C> {
    fn output(&mut self) -> &mut Output;

    fn encode(&mut self, component: &C) -> Result<(), EncoderError>;

    fn end(&mut self) -> Result<(), EncoderError>;
}

impl<C, E: BufferedEncoder<C>> Encoder<C> for E {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut C>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        if self.output().begin(component.is_none())? {
            match component {
                Some(component) => self.encode(component),
                None => self.end(),
            }
            .inspect_err(|_| self.output().phase = Phase::Failed)?;
        }
        Ok(self.output().drain(output))
    }

    fn finish(mut self) -> Result<(), EncoderError> {
        self.output().finish()
    }
}

use crate::encoder::{EncoderError, EncoderStatus};
use crate::json::JsonEncoder;
use serde::Serialize;

#[derive(Default)]
enum Phase {
    #[default]
    Event,
    Prefix,
    Json,
    Suffix,
}

#[derive(Default)]
pub(in crate::llm::text) struct SseEncoder {
    json: JsonEncoder,
    phase: Phase,
    offset: usize,
    pending: bool,
}

impl SseEncoder {
    pub(in crate::llm::text) fn write_event(
        &mut self,
        header: &'static [u8],
        value: &impl Serialize,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<bool, EncoderError> {
        match self.next_event(Some(header), value, &mut output[*written..])? {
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

    pub(in crate::llm::text) fn pending(&self) -> bool {
        self.pending
    }

    pub(in crate::llm::text) fn next(
        &mut self,
        value: &impl Serialize,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        self.next_event(None, value, output)
    }

    fn next_event(
        &mut self,
        header: Option<&'static [u8]>,
        value: &impl Serialize,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        self.pending = true;
        let mut written = 0;
        if matches!(self.phase, Phase::Event) {
            if let Some(header) = header {
                let (count, complete) = Self::write(header, &mut self.offset, output);
                written += count;
                if !complete {
                    return Ok(EncoderStatus::NeedOutput { written });
                }
            }
            self.phase = Phase::Prefix;
        }
        if matches!(self.phase, Phase::Prefix) {
            let (count, complete) =
                Self::write(b"data: ", &mut self.offset, &mut output[written..]);
            written += count;
            if !complete {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.phase = Phase::Json;
        }
        if matches!(self.phase, Phase::Json) {
            let status = self
                .json
                .serialize_next(None, value, &mut output[written..])?;
            let (count, complete) = match status {
                EncoderStatus::NeedOutput { written } => (written, false),
                EncoderStatus::ComponentFinished { written } => (written, true),
                EncoderStatus::Finished { .. } => return Err(EncoderError::InvalidState),
            };
            // Valid raw JSON views may contain line breaks outside strings.
            for byte in &mut output[written..written + count] {
                if matches!(*byte, b'\r' | b'\n') {
                    *byte = b' ';
                }
            }
            written += count;
            if !complete {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.json.restart_document()?;
            self.phase = Phase::Suffix;
        }
        let (count, complete) = Self::write(b"\n\n", &mut self.offset, &mut output[written..]);
        written += count;
        if complete {
            self.phase = Phase::Event;
            self.pending = false;
            Ok(EncoderStatus::ComponentFinished { written })
        } else {
            Ok(EncoderStatus::NeedOutput { written })
        }
    }

    pub(in crate::llm::text) fn write(
        bytes: &[u8],
        offset: &mut usize,
        output: &mut [u8],
    ) -> (usize, bool) {
        let count = output.len().min(bytes.len() - *offset);
        output[..count].copy_from_slice(&bytes[*offset..*offset + count]);
        *offset += count;
        let complete = *offset == bytes.len();
        if complete {
            *offset = 0;
        }
        (count, complete)
    }
}

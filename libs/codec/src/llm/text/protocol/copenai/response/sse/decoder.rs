use super::component::ChunkWire;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::SSETextResponseComponent;
use crate::llm::text::response::sse::decoder::{SseFrameError, SseResponseReader};

#[derive(Debug, thiserror::Error)]
pub enum SseResponseDecodeError {
    #[error("invalid JSON in chat response event: {0}")]
    Json(#[from] JsonDecodeError),
    #[error("invalid chat response chunk: {0}")]
    InvalidChunk(&'static str),
    #[error("SSE line or data payload exceeds 1 MiB")]
    EventTooLarge,
    #[error("chat response stream ended before [DONE]")]
    IncompleteStream,
    #[error("invalid SSE response decoder state")]
    InvalidState,
}

#[derive(Default)]
pub struct CompatibleOpenAISseResponseDecoder {
    reader: SseResponseReader,
    done: bool,
    provider_error: bool,
    failed: bool,
}

impl CompatibleOpenAISseResponseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Decoder for CompatibleOpenAISseResponseDecoder {
    type Component<'a> = SSETextResponseComponent<&'a str>;
    type Error = SseResponseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        if self.failed {
            return Err(SseResponseDecodeError::InvalidState);
        }
        if self.done {
            return Ok(DecoderStatus::Finished);
        }
        let Some(frame) = self
            .reader
            .advance(input)
            .map_err(|SseFrameError::EventTooLarge| SseResponseDecodeError::EventTooLarge)
            .inspect_err(|_| self.failed = true)?
        else {
            return if !eof {
                Ok(DecoderStatus::NeedInput)
            } else if self.provider_error {
                self.done = true;
                Ok(DecoderStatus::Finished)
            } else {
                self.failed = true;
                Err(SseResponseDecodeError::IncompleteStream)
            };
        };
        if self.reader.current(&frame).data == b"[DONE]" {
            self.done = true;
            return Ok(DecoderStatus::Finished);
        }
        if self.provider_error {
            self.failed = true;
            return Err(SseResponseDecodeError::InvalidState);
        }
        self.reader
            .prepare(&frame)
            .inspect_err(|_| self.failed = true)?;
        let wire: ChunkWire<'a> = self
            .reader
            .deserialize(&frame)
            .inspect_err(|_| self.failed = true)?;
        let component = SSETextResponseComponent::try_from(wire)
            .map_err(SseResponseDecodeError::InvalidChunk)
            .inspect_err(|_| self.failed = true)?;
        self.provider_error = component.error.is_some();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed {
            Err(SseResponseDecodeError::InvalidState)
        } else if self.done {
            Ok(())
        } else {
            Err(SseResponseDecodeError::IncompleteStream)
        }
    }
}

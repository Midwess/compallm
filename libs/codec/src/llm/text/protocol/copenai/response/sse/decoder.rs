use super::streamed::StreamedChunk;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::SSETextResponseComponent;
use crate::llm::text::response::sse::decoder::{SseFrameError, SseFramer};

#[derive(Debug, thiserror::Error)]
pub enum SseResponseDecodeError {
    #[error("invalid JSON in chat response event: {0}")]
    Json(#[from] JsonDecodeError),
    #[error("invalid chat response chunk: {0}")]
    InvalidChunk(&'static str),
    #[error("SSE header line exceeds 8 MiB")]
    EventTooLarge,
    #[error("chat response stream ended before [DONE]")]
    IncompleteStream,
    #[error("invalid SSE response decoder state")]
    InvalidState,
}

#[derive(Default)]
pub struct CompatibleOpenAISseResponseDecoder {
    reader: SseFramer,
    streamed: StreamedChunk,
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
            .advance_fragmented(input, true, |bytes| self.streamed.push(bytes))
            .map_err(|error| match error {
                SseFrameError::EventTooLarge => SseResponseDecodeError::EventTooLarge,
                SseFrameError::Json(error) => SseResponseDecodeError::Json(error),
                SseFrameError::InvalidProjection => SseResponseDecodeError::InvalidState,
            })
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
        let done = if frame.streamed() {
            self.streamed.seal().inspect_err(|_| self.failed = true)?
        } else {
            self.reader.current(&frame).data == b"[DONE]"
        };
        if done {
            self.done = true;
            return Ok(DecoderStatus::Finished);
        }
        if self.provider_error {
            self.failed = true;
            return Err(SseResponseDecodeError::InvalidState);
        }
        if frame.streamed() {
            let component = self
                .streamed
                .component()
                .map_err(SseResponseDecodeError::InvalidChunk)
                .inspect_err(|_| self.failed = true)?;
            self.provider_error = component.error().is_some();
            return Ok(DecoderStatus::Component(component));
        }
        let wire = self
            .streamed
            .contiguous(self.reader.current(&frame).data)
            .inspect_err(|_| self.failed = true)?;
        let component = SSETextResponseComponent::try_from(wire)
            .map_err(SseResponseDecodeError::InvalidChunk)
            .inspect_err(|_| self.failed = true)?;
        self.provider_error = component.error().is_some();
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

use super::component::Chunk;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{Collection, SSETextResponseComponent};
use crate::llm::text::response::sse::encoder::SseEncoder;
use serde::Serialize;

#[derive(Default)]
pub struct CompatibleOpenAISseResponseEncoder {
    sse: SseEncoder,
    terminal_error: bool,
    finalizing: bool,
    finished: bool,
    failed: bool,
    offset: usize,
    seen_content: bool,
    created: Option<u64>,
}

impl CompatibleOpenAISseResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<S: Serialize + AsRef<str>> Encoder<SSETextResponseComponent<S>>
    for CompatibleOpenAISseResponseEncoder
{
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut SSETextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        if self.failed {
            return Err(EncoderError::InvalidState);
        }
        if let Some(component) = component {
            if self.finalizing || (self.terminal_error && !self.sse.pending()) {
                return Err(EncoderError::InvalidState);
            }
            if !self.sse.pending() {
                self.terminal_error = component.error().is_some();
            }
            let created = component.metadata().created.unwrap_or_else(|| {
                *self.created.get_or_insert_with(
                    crate::llm::text::component::ResponseMetadata::response_timestamp,
                )
            });
            self.created.get_or_insert(created);
            let status = self
                .sse
                .next(&Chunk(component, !self.seen_content, created), output)
                .inspect_err(|_| self.failed = true)?;
            if matches!(status, EncoderStatus::ComponentFinished { .. }) {
                self.seen_content |= match component.choices() {
                    Some(Collection::Single(choice)) => choice.output.content.is_some(),
                    Some(Collection::Owned(choices)) => {
                        choices.iter().any(|choice| choice.output.content.is_some())
                    }
                    Some(Collection::View(_)) => true,
                    None => false,
                };
            }
            return Ok(status);
        }
        if self.sse.pending() {
            return Err(EncoderError::InvalidState);
        }
        self.finalizing = true;
        if self.finished || self.terminal_error {
            self.finished = true;
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        let (written, complete) = SseEncoder::write(b"data: [DONE]\n\n", &mut self.offset, output);
        self.finished = complete;
        if complete {
            Ok(EncoderStatus::Finished { written })
        } else {
            Ok(EncoderStatus::NeedOutput { written })
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed {
            Err(EncoderError::InvalidState)
        } else if !self.finished {
            Err(EncoderError::IncompleteInput)
        } else {
            Ok(())
        }
    }
}

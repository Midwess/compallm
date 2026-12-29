use super::streamed::StreamedChunk;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::{Collection, SSETextResponseComponent};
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
    eof_completion: Option<ChoiceCompletion>,
}

#[derive(Default)]
struct ChoiceCompletion {
    seen: u128,
    finished: u128,
    requires_done: bool,
}

impl ChoiceCompletion {
    fn observe(&mut self, component: &SSETextResponseComponent<&str>) {
        if self.requires_done {
            return;
        }
        match component.choices() {
            Some(Collection::Single(choice)) => self.update(choice.index, choice.finish_reason),
            Some(Collection::Owned(choices)) => {
                for choice in choices {
                    self.update(choice.index, choice.finish_reason);
                }
            }
            Some(Collection::View(view)) => {
                let Some(choices) = view.items() else {
                    self.requires_done = true;
                    return;
                };
                for choice in choices {
                    let index = choice
                        .member("index")
                        .and_then(|value| value.as_str().parse().ok());
                    let Some(index) = index else {
                        self.requires_done = true;
                        return;
                    };
                    let reason = choice.member("finish_reason");
                    let mut scratch = [0; 32];
                    let finish_reason = reason
                        .as_ref()
                        .and_then(|reason| reason.decode_string(&mut scratch).ok());
                    self.update(index, finish_reason);
                }
            }
            None => {}
        }
    }

    fn update(&mut self, index: u32, finish_reason: Option<&str>) {
        let Some(bit) = 1u128.checked_shl(index) else {
            self.requires_done = true;
            return;
        };
        self.seen |= bit;
        match finish_reason {
            Some(
                "stop" | "length" | "tool_calls" | "function_call" | "content_filter" | "refusal",
            ) => self.finished |= bit,
            Some(_) => self.requires_done = true,
            None => self.finished &= !bit,
        }
    }

    fn complete(&self) -> bool {
        !self.requires_done && self.seen != 0 && self.seen == self.finished
    }
}

impl CompatibleOpenAISseResponseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Accept clean EOF at an SSE event boundary when all observed choices have finished.
    /// Choice indices outside 0..128 still require `[DONE]`.
    pub fn allow_eof_after_finish_reason(mut self) -> Self {
        self.eof_completion = Some(ChoiceCompletion::default());
        self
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
            } else if self.provider_error
                || (self.reader.at_event_boundary()
                    && self
                        .eof_completion
                        .as_ref()
                        .is_some_and(ChoiceCompletion::complete))
            {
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
        let component = if frame.streamed() {
            self.streamed
                .component()
                .map_err(SseResponseDecodeError::InvalidChunk)
                .inspect_err(|_| self.failed = true)?
        } else {
            let wire = self
                .streamed
                .contiguous(self.reader.current(&frame).data)
                .inspect_err(|_| self.failed = true)?;
            SSETextResponseComponent::try_from(wire)
                .map_err(SseResponseDecodeError::InvalidChunk)
                .inspect_err(|_| self.failed = true)?
        };
        self.provider_error = component.error().is_some();
        if let Some(completion) = &mut self.eof_completion {
            completion.observe(&component);
        }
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

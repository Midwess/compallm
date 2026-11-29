use super::super::wire::{StopReason, Usage};
use super::component::Event;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::{
    Collection, Content, ResponseChoice, ResponseMetadata, Role, SSETextResponseComponent,
    TextDelta,
};
use crate::llm::text::response::sse::decoder::SseResponseReader;
use compallm_serde_rules::borrowed::Text;
use std::cell::Cell;

#[derive(Debug, thiserror::Error)]
pub enum AnthropicSseResponseDecodeError {
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
    #[error("SSE line or data payload exceeds 1 MiB")]
    EventTooLarge,
    #[error("invalid Anthropic stream: {0}")]
    InvalidEvent(&'static str),
    #[error("unsupported Anthropic content block or delta")]
    UnsupportedContent,
    #[error("Anthropic stream error before message_start ({code}): {message}")]
    Provider { code: u32, message: String },
    #[error("Anthropic stream ended before message_stop")]
    IncompleteStream,
    #[error("invalid Anthropic SSE decoder state")]
    InvalidState,
}

struct State {
    id: String,
    model: String,
    usage: Usage,
    block: Option<u32>,
    next_index: u32,
    started: bool,
    stopping: bool,
    done: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            id: String::with_capacity(4096),
            model: String::with_capacity(4096),
            usage: Usage::default(),
            block: None,
            next_index: 0,
            started: false,
            stopping: false,
            done: false,
        }
    }
}

#[derive(Default)]
pub struct AnthropicSseResponseDecoder {
    sse: SseResponseReader,
    state: State,
    failed: Cell<bool>,
}

impl AnthropicSseResponseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Decoder for AnthropicSseResponseDecoder {
    type Component<'a> = SSETextResponseComponent<&'a str>;
    type Error = AnthropicSseResponseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        if self.failed.replace(true) {
            return Err(Self::Error::InvalidState);
        }
        let frame = loop {
            if self.state.done {
                self.failed.set(false);
                return Ok(DecoderStatus::Finished);
            }
            let Some(frame) = self
                .sse
                .advance(input)
                .map_err(|_| Self::Error::EventTooLarge)?
            else {
                if eof {
                    return Err(Self::Error::IncompleteStream);
                }
                self.failed.set(false);
                return Ok(DecoderStatus::NeedInput);
            };
            self.sse.prepare(&frame)?;
            let event: Event<'_> = self.sse.deserialize(&frame)?;
            let name = self.sse.current(&frame).name;
            if name != Some(event.kind.as_bytes()) {
                return Err(Self::Error::InvalidEvent(
                    "event name does not match JSON type",
                ));
            }
            if self.state.accept(event)? {
                break frame;
            }
        };
        let event: Event<'_> = self.sse.deserialize(&frame)?;
        let component = self.state.component(event)?;
        self.failed.set(false);
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed.get() {
            Err(Self::Error::InvalidState)
        } else if !self.state.done {
            Err(Self::Error::IncompleteStream)
        } else {
            Ok(())
        }
    }
}

impl State {
    fn accept(&mut self, event: Event<'_>) -> Result<bool, AnthropicSseResponseDecodeError> {
        use AnthropicSseResponseDecodeError as E;
        match event.kind {
            "ping" => Ok(false),
            "error" => {
                let error = event
                    .error
                    .ok_or(E::InvalidEvent("missing provider error"))?;
                if !self.started {
                    let error = crate::llm::text::component::ResponseError::from(error);
                    return Err(E::Provider {
                        code: error.code,
                        message: error.message.to_owned(),
                    });
                }
                self.done = true;
                Ok(true)
            }
            "message_start" if !self.started => {
                let message = event.message.ok_or(E::InvalidEvent("missing message"))?;
                if message.kind != "message"
                    || message.role != "assistant"
                    || message.id.is_empty()
                    || message.model.is_empty()
                {
                    return Err(E::InvalidEvent("invalid message metadata"));
                }
                self.id.push_str(message.id);
                self.model.push_str(message.model);
                self.usage = message.usage.unwrap_or_default();
                self.started = true;
                Ok(true)
            }
            "content_block_start"
                if self.started
                    && !self.stopping
                    && self.block.is_none()
                    && event.index == Some(self.next_index) =>
            {
                let block = event
                    .content_block
                    .ok_or(E::InvalidEvent("missing content block"))?;
                if block.kind != "text" {
                    return Err(E::UnsupportedContent);
                }
                let Text(text) = block.text.ok_or(E::InvalidEvent("missing block text"))?;
                self.block = event.index;
                Ok(!text.is_empty())
            }
            "content_block_delta" if self.block.is_some() && event.index == self.block => {
                let delta = event
                    .delta
                    .ok_or(E::InvalidEvent("missing content delta"))?;
                if !matches!(delta.kind, Some(Text("text_delta"))) {
                    return Err(E::UnsupportedContent);
                }
                if delta.text.is_none() {
                    return Err(E::InvalidEvent("missing delta text"));
                }
                Ok(true)
            }
            "content_block_stop" if self.block.is_some() && event.index == self.block => {
                self.block = None;
                self.next_index = self
                    .next_index
                    .checked_add(1)
                    .ok_or(E::InvalidEvent("block index overflow"))?;
                Ok(false)
            }
            "message_delta" if self.started && self.block.is_none() => {
                let delta = event
                    .delta
                    .ok_or(E::InvalidEvent("missing message delta"))?;
                if let Some(usage) = event.usage {
                    self.usage.update(usage);
                }
                self.stopping |= delta.stop_reason.is_some();
                Ok(delta.stop_reason.is_some() || event.usage.is_some())
            }
            "message_stop" if self.stopping && self.block.is_none() => {
                self.done = true;
                Ok(false)
            }
            "message_start"
            | "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_delta"
            | "message_stop" => Err(E::InvalidEvent("unexpected event")),
            _ => Ok(false),
        }
    }

    fn component<'a>(
        &'a self,
        event: Event<'a>,
    ) -> Result<SSETextResponseComponent<&'a str>, AnthropicSseResponseDecodeError> {
        use AnthropicSseResponseDecodeError as E;
        let mut output = TextDelta::default();
        let mut usage = None;
        let mut native_finish_reason = None;
        let error = event
            .error
            .filter(|_| event.kind == "error")
            .map(Into::into);
        match event.kind {
            "message_start" => output.role = Some(Role::Assistant),
            "content_block_start" => {
                output.content = event
                    .content_block
                    .and_then(|value| value.text)
                    .map(|Text(text)| Content::Text(text))
            }
            "content_block_delta" => {
                output.content = event
                    .delta
                    .and_then(|value| value.text)
                    .map(|Text(text)| Content::Text(text))
            }
            "message_delta" => {
                native_finish_reason = event
                    .delta
                    .and_then(|value| value.stop_reason)
                    .map(|Text(text)| text);
                if self.usage.input_tokens.is_some() && self.usage.output_tokens.is_some() {
                    usage = Some(self.usage.try_into().map_err(E::InvalidEvent)?);
                }
            }
            _ => {}
        }
        let finish_reason = native_finish_reason.map(StopReason::normalize);
        Ok(SSETextResponseComponent {
            metadata: ResponseMetadata {
                id: &self.id,
                created: None,
                model: &self.model,
                provider: None,
                system_fingerprint: None,
                service_tier: None,
            },
            choices: if error.is_some()
                || (event.kind == "message_delta" && finish_reason.is_none())
            {
                Collection::Owned(Vec::new())
            } else {
                Collection::Single(ResponseChoice {
                    index: 0,
                    output,
                    finish_reason,
                    native_finish_reason,
                    logprobs: None,
                })
            },
            usage,
            error,
        })
    }
}

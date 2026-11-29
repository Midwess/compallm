use super::component::Event;
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::JsonDecodeError;
use crate::llm::text::component::{
    Collection, Content, ResponseChoice, ResponseError, ResponseMetadata, SSETextResponseComponent,
    TextDelta,
};
use crate::llm::text::response::sse::decoder::SseResponseReader;
use compallm_serde_rules::borrowed::Text;
use std::cell::Cell;

#[derive(Debug, thiserror::Error)]
pub enum OpenAIResponseSseDecodeError {
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
    #[error("SSE line or data payload exceeds 1 MiB")]
    EventTooLarge,
    #[error("invalid Responses API event: {0}")]
    InvalidEvent(&'static str),
    #[error("Responses API stream ended before a terminal event")]
    IncompleteStream,
    #[error("invalid Responses API SSE decoder state")]
    InvalidState,
    #[error("Responses API provider error before response.created: {0}")]
    Provider(String),
}

pub struct OpenAIResponseSseDecoder {
    sse: SseResponseReader,
    id: String,
    model: String,
    created: Option<u64>,
    active: Option<u32>,
    next_index: u32,
    done: bool,
    failed: Cell<bool>,
}

impl Default for OpenAIResponseSseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAIResponseSseDecoder {
    pub fn new() -> Self {
        Self {
            sse: SseResponseReader::default(),
            id: String::with_capacity(4096),
            model: String::with_capacity(4096),
            created: None,
            active: None,
            next_index: 0,
            done: false,
            failed: Cell::new(false),
        }
    }
}

impl Decoder for OpenAIResponseSseDecoder {
    type Component<'a> = SSETextResponseComponent<&'a str>;
    type Error = OpenAIResponseSseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        if self.failed.replace(true) {
            return Err(Self::Error::InvalidState);
        }
        let frame = loop {
            if self.done {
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
            if name.is_some_and(|name| name != event.kind.as_bytes()) {
                return Err(Self::Error::InvalidEvent(
                    "event name does not match JSON type",
                ));
            }
            match event.kind {
                "response.created" if self.created.is_none() => {
                    let response = event
                        .response
                        .ok_or(Self::Error::InvalidEvent("missing response"))?;
                    if response.id.is_empty() || response.model.is_empty() {
                        return Err(Self::Error::InvalidEvent("missing response id or model"));
                    }
                    self.id.push_str(response.id);
                    self.model.push_str(response.model);
                    self.created = Some(response.created_at);
                    break frame;
                }
                "response.output_item.added"
                    if self.created.is_some()
                        && self.active.is_none()
                        && event.output_index == Some(self.next_index) =>
                {
                    if !event.item.is_some_and(|item| item.kind == "message") {
                        return Err(Self::Error::InvalidEvent(
                            "only message items are supported",
                        ));
                    }
                    self.active = event.output_index;
                }
                "response.output_text.delta" | "response.refusal.delta"
                    if self.active.is_some()
                        && event.output_index == self.active
                        && event.delta.is_some() =>
                {
                    break frame;
                }
                "response.output_item.done"
                    if self.active.is_some()
                        && event.output_index == self.active
                        && event.item.is_some_and(|item| item.kind == "message") =>
                {
                    self.active = None;
                    self.next_index = self
                        .next_index
                        .checked_add(1)
                        .ok_or(Self::Error::InvalidEvent("output index overflow"))?;
                }
                "response.completed" | "response.failed" | "response.incomplete" => {
                    let response = event
                        .response
                        .ok_or(Self::Error::InvalidEvent("missing terminal response"))?;
                    if self.created.is_none()
                        || response.id != self.id
                        || response.created_at != self.created.unwrap_or_default()
                        || event.kind.strip_prefix("response.") != Some(response.status)
                        || (event.kind == "response.completed" && self.active.is_some())
                    {
                        return Err(Self::Error::InvalidEvent("invalid terminal response"));
                    }
                    self.done = true;
                    break frame;
                }
                "error" => {
                    let Text(message) = event
                        .message
                        .ok_or(Self::Error::InvalidEvent("missing error message"))?;
                    if self.created.is_none() {
                        return Err(Self::Error::Provider(message.to_owned()));
                    }
                    self.done = true;
                    break frame;
                }
                "response.in_progress"
                | "response.content_part.added"
                | "response.content_part.done"
                | "response.output_text.done"
                | "response.refusal.done" => {}
                _ => {
                    return Err(Self::Error::InvalidEvent(
                        "unsupported or out-of-order event",
                    ));
                }
            }
        };
        let event: Event<'_> = self.sse.deserialize(&frame)?;
        let mut usage = None;
        let mut error = None;
        let choices = match event.kind {
            "response.output_text.delta" | "response.refusal.delta" => {
                let Text(value) = event.delta.ok_or(Self::Error::InvalidState)?;
                let output = if event.kind == "response.output_text.delta" {
                    TextDelta {
                        content: Some(Content::Text(value)),
                        ..TextDelta::default()
                    }
                } else {
                    TextDelta {
                        refusal: Some(value),
                        ..TextDelta::default()
                    }
                };
                Collection::Single(ResponseChoice {
                    index: event.output_index.ok_or(Self::Error::InvalidState)?,
                    output,
                    finish_reason: None,
                    native_finish_reason: None,
                    logprobs: None,
                })
            }
            _ => {
                let response = event.response;
                if event.kind != "response.created" {
                    usage = response.and_then(|value| {
                        if event.kind == "response.failed" || event.kind == "response.incomplete" {
                            error = Some(ResponseError {
                                code: 500,
                                message: value
                                    .error
                                    .map_or("Responses API did not complete", |error| {
                                        error.message
                                    }),
                                metadata: None,
                            });
                        }
                        value.usage.map(Into::into)
                    });
                }
                if let Some(Text(message)) = event.message.filter(|_| event.kind == "error") {
                    error = Some(ResponseError {
                        code: 500,
                        message,
                        metadata: None,
                    });
                }
                Collection::Owned(Vec::new())
            }
        };
        self.failed.set(false);
        Ok(DecoderStatus::Component(SSETextResponseComponent {
            metadata: ResponseMetadata {
                id: &self.id,
                model: &self.model,
                created: self.created,
                provider: None,
                service_tier: None,
                system_fingerprint: None,
            },
            choices,
            usage,
            error,
        }))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed.get() {
            Err(Self::Error::InvalidState)
        } else if !self.done {
            Err(Self::Error::IncompleteStream)
        } else {
            Ok(())
        }
    }
}

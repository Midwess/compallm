use super::super::text::GeminiTextResponseDecoder;
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::llm::text::component::{
    Collection, ResponseChoice, ResponseError, ResponseMetadata, ResponseUsage,
    SSETextResponseComponent, TextDelta, TextResponseComponent, ToolCallDelta,
};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::sse::decoder::{SseFrameError, SseFramer};
use crate::llm::text::response::text::decoder::RetainedText;
use std::ops::Range;

type Span = Range<usize>;

#[derive(Default)]
struct Chunk {
    metadata: Option<ResponseMetadata<Span>>,
    choice: Option<ResponseChoice<TextDelta<Span>, Span>>,
    usage: Option<ResponseUsage<Span>>,
    error: Option<ResponseError<Span>>,
    finish: Option<(u32, Option<Span>, Option<Span>)>,
}

#[derive(Default)]
struct Parser {
    json: GeminiTextResponseDecoder,
    text: RetainedText,
    chunk: Chunk,
}

impl Parser {
    fn reset(&mut self) {
        self.json.reset();
        self.text.clear();
        self.chunk = Chunk::default();
    }

    fn read(&mut self, mut input: &[u8], eof: bool) -> Result<(), DecoderError> {
        loop {
            let component = match self.json.next(&mut input, eof)? {
                DecoderStatus::Component(component) => component,
                DecoderStatus::NeedInput if !eof => return Ok(()),
                DecoderStatus::Finished if eof => return Ok(()),
                _ => return Err(DecoderError::IncompleteInput),
            };
            let mut retain = |value: &str| self.text.push(value);
            match component {
                TextResponseComponent::Metadata(value) => {
                    self.chunk.metadata = Some(value.map_text(retain))
                }
                TextResponseComponent::FinishReason {
                    scope: crate::llm::text::component::ResponseScope::Choice(index),
                    normalized,
                    native,
                } => {
                    self.chunk.finish =
                        Some((index, normalized.map(&mut retain), native.map(retain)));
                }
                TextResponseComponent::Choice(value) if self.chunk.choice.is_none() => {
                    self.chunk.choice = Some(value.map_output(
                        |output, retain| {
                            let message = output.message;
                            TextDelta {
                                role: (message.content.is_some()
                                    || message.tool_calls.is_some()
                                    || message.reasoning_details.is_some())
                                .then_some(message.role),
                                content: message
                                    .content
                                    .map(|content| content.map_text(&mut *retain)),
                                tool_calls: message.tool_calls.map(|calls| match calls {
                                    Collection::Single(call) => Collection::Single(ToolCallDelta {
                                        index: 0,
                                        id: (!call.id.is_empty()).then(|| retain(call.id)),
                                        kind: Some(call.kind),
                                        name: Some(retain(call.function.name)),
                                        arguments: (!call.function.arguments.as_ref().is_empty())
                                            .then(|| retain(call.function.arguments.as_ref())),
                                    }),
                                    _ => {
                                        unreachable!("Gemini candidate only produces a single call")
                                    }
                                }),
                                reasoning_details: message.reasoning_details.map(|details| {
                                    match details {
                                        Collection::Single(detail) => {
                                            Collection::Single(detail.map_text(&mut *retain))
                                        }
                                        _ => unreachable!(
                                            "Gemini candidate only produces a single thought"
                                        ),
                                    }
                                }),
                                ..Default::default()
                            }
                        },
                        &mut retain,
                    ));
                    if let Some((index, normalized, native)) = self.chunk.finish.take() {
                        let choice = self
                            .chunk
                            .choice
                            .as_mut()
                            .ok_or(DecoderError::InvalidState)?;
                        if choice.index != index {
                            return Err(DecoderError::InvalidState);
                        }
                        choice.finish_reason = normalized;
                        choice.native_finish_reason = native;
                    }
                }
                TextResponseComponent::Choice(_) => {
                    return Err(DecoderError::Unsupported("multiple Gemini SSE candidates"));
                }
                TextResponseComponent::Usage(value) => {
                    self.chunk.usage = Some(value.map_text(retain))
                }
                TextResponseComponent::Error(value) => {
                    self.chunk.error = Some(value.map_text(retain))
                }
                _ => return Err(DecoderError::InvalidState),
            }
        }
    }

    fn component(&self) -> Option<SSETextResponseComponent<&str>> {
        let chunk = &self.chunk;
        if chunk.metadata.is_none()
            && chunk.choice.is_none()
            && chunk.usage.is_none()
            && chunk.error.is_none()
        {
            return None;
        }
        let borrow = |span| &self.text[span];
        let metadata = chunk
            .metadata
            .clone()
            .map(|value| value.map_text(borrow))
            .unwrap_or(ResponseMetadata {
                id: "",
                model: "",
                created: None,
                provider: None,
                system_fingerprint: None,
                service_tier: None,
                incomplete: None,
            });
        let choices = chunk.choice.clone().map_or_else(
            || Collection::Owned(Vec::new()),
            |value| Collection::Single(value.map_output(TextDelta::map_text, &mut { borrow })),
        );
        Some(SSETextResponseComponent::from_chunk(
            metadata,
            choices,
            chunk.usage.clone().map(|value| value.map_text(borrow)),
            chunk.error.clone().map(|value| value.map_text(borrow)),
        ))
    }
}

#[derive(Default)]
pub struct GeminiSseResponseDecoder {
    framer: SseFramer,
    parser: Parser,
    state: DecodeState,
    done: bool,
    emitted: bool,
    reset: bool,
    provider_error: bool,
}

impl GeminiSseResponseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Decoder for GeminiSseResponseDecoder {
    type Component<'a> = SSETextResponseComponent<&'a str>;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        self.state.begin(DecoderError::InvalidState)?;
        if self.done {
            self.state.succeeded();
            return Ok(DecoderStatus::Finished);
        }
        loop {
            if std::mem::take(&mut self.reset) {
                self.parser.reset();
            }
            let mut parse_error = None;
            let frame = self
                .framer
                .advance_fragmented(input, false, |bytes| {
                    self.parser.read(bytes, false).map_err(|error| {
                        parse_error = Some(error);
                        SseFrameError::InvalidProjection
                    })
                })
                .map_err(|error| match error {
                    SseFrameError::EventTooLarge => DecoderError::LimitExceeded("SSE header"),
                    SseFrameError::Json(error) => error.into(),
                    SseFrameError::InvalidProjection => {
                        parse_error.unwrap_or(DecoderError::InvalidState)
                    }
                })?;
            if frame.is_none() {
                if !eof {
                    self.state.succeeded();
                    return Ok(DecoderStatus::NeedInput);
                }
                if self.framer.has_pending_data() || !self.emitted {
                    return Err(DecoderError::IncompleteInput);
                }
                self.done = true;
                self.state.succeeded();
                return Ok(DecoderStatus::Finished);
            }
            if self.provider_error {
                return Err(DecoderError::InvalidInput("Gemini SSE event after error"));
            }
            self.parser.read(&[], true)?;
            self.reset = true;
            if self.parser.chunk.metadata.is_some()
                || self.parser.chunk.choice.is_some()
                || self.parser.chunk.usage.is_some()
                || self.parser.chunk.error.is_some()
            {
                break;
            }
        }
        let component = self.parser.component().ok_or(DecoderError::InvalidState)?;
        self.provider_error = component.error().is_some();
        self.emitted = true;
        self.state.succeeded();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.state.finish(
            self.done,
            DecoderError::InvalidState,
            DecoderError::IncompleteInput,
        )
    }
}

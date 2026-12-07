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
    choices: super::super::super::parts::Items<ResponseChoice<TextDelta<Span>, Span>>,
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
                TextResponseComponent::Choice(value) => {
                    let mut choice = value.map_output(
                        |output, retain| {
                            let message = output.message;
                            TextDelta {
                                gemini_grounding: output.gemini_grounding.map_text(&mut *retain),
                                role: (message.content.is_some()
                                    || message.tool_calls.is_some()
                                    || message.reasoning_details.is_some())
                                .then_some(message.role),
                                content: message
                                    .content
                                    .map(|content| content.map_text(&mut *retain)),
                                tool_calls: message.tool_calls.map(|calls| {
                                    let mut index = 0;
                                    calls.map(
                                        |call| {
                                            let delta = ToolCallDelta {
                                                index,
                                                id: (!call.id.is_empty()).then(|| retain(call.id)),
                                                kind: Some(call.kind),
                                                name: Some(retain(call.function.name)),
                                                arguments: (!call
                                                    .function
                                                    .arguments
                                                    .as_ref()
                                                    .is_empty())
                                                .then(|| retain(call.function.arguments.as_ref())),
                                            };
                                            index += 1;
                                            delta
                                        },
                                        |_| unreachable!("Gemini candidate uses typed calls"),
                                    )
                                }),
                                reasoning_details: message.reasoning_details.map(|details| {
                                    match details {
                                        Collection::Single(detail) => {
                                            Collection::Single(detail.map_text(&mut *retain))
                                        }
                                        Collection::Owned(details) => Collection::Owned(
                                            details
                                                .into_iter()
                                                .map(|detail| detail.map_text(&mut *retain))
                                                .collect(),
                                        ),
                                        Collection::View(_) => {
                                            unreachable!("Gemini candidate uses typed reasoning")
                                        }
                                    }
                                }),
                                ..Default::default()
                            }
                        },
                        &mut retain,
                    );
                    if let Some((index, normalized, native)) = self.chunk.finish.take() {
                        if choice.index != index {
                            return Err(DecoderError::InvalidState);
                        }
                        choice.finish_reason = normalized;
                        choice.native_finish_reason = native;
                    }
                    self.chunk.choices.push(choice);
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
            && chunk.choices.is_empty()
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
        let mut choices = chunk
            .choices
            .iter()
            .cloned()
            .map(|choice| choice.map_output(TextDelta::map_text, &mut { borrow }));
        let choices = match choices.next() {
            None => Collection::Owned(Vec::new()),
            Some(first) if chunk.choices.len() == 1 => Collection::Single(first),
            Some(first) => Collection::Owned(std::iter::once(first).chain(choices).collect()),
        };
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
                || !self.parser.chunk.choices.is_empty()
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

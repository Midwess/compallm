use super::super::wire::{ErrorWire, UsageWire};
use super::component::{ChoicesWire, ChunkWire};
use super::decoder::SseResponseDecodeError;
use crate::decoder::DecoderStatus;
use crate::json::{JsonContainer, JsonDecodeError, JsonDecoder, JsonToken};
use crate::llm::text::component::{
    Collection, ResponseError, ResponseMetadata, ResponseUsage, SSETextResponseComponent,
    StreamChoices, TextDelta,
};
use crate::llm::text::response::{sse::decoder::SseFrameError, text::decoder::RetainedText};
use std::ops::Range;

#[derive(Default)]
enum Input {
    #[default]
    Unknown,
    Json,
    Done(usize),
}

#[derive(Clone, Copy)]
enum Field {
    Choices,
    Usage,
    Error,
}

#[derive(Default)]
struct Chunk {
    open: bool,
    closed: bool,
    skip: usize,
    id: Option<Range<usize>>,
    model: Option<Range<usize>>,
    provider: Option<Range<usize>>,
    fingerprint: Option<Range<usize>>,
    tier: Option<Range<usize>>,
    created: Option<u64>,
    choices: Option<StreamChoices<Range<usize>>>,
    usage: Option<ResponseUsage<Range<usize>>>,
    error: Option<ResponseError<Range<usize>>>,
    pending: Option<Field>,
}

pub(super) struct StreamedChunk {
    input: Input,
    chunk: Chunk,
    json: JsonContainer,
    text: RetainedText,
    sealed: bool,
}

impl Default for StreamedChunk {
    fn default() -> Self {
        Self {
            input: Input::Unknown,
            chunk: Chunk::default(),
            json: JsonContainer::new(JsonDecoder::new()),
            text: RetainedText::default(),
            sealed: false,
        }
    }
}

impl StreamedChunk {
    const DONE: &'static [u8] = b"[DONE]";

    pub(super) fn contiguous<'a>(
        &'a mut self,
        payload: &'a [u8],
    ) -> Result<ChunkWire<'a>, JsonDecodeError> {
        self.sealed = true;
        self.json.deserialize_document(payload)
    }

    pub(super) fn push(&mut self, mut input: &[u8]) -> Result<(), SseFrameError> {
        if self.sealed {
            self.input = Input::Unknown;
            self.chunk = Chunk::default();
            self.json.restart_document();
            self.text.clear();
            self.sealed = false;
        }
        if matches!(self.input, Input::Unknown) {
            while input
                .first()
                .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
            {
                input = &input[1..];
            }
            let Some(byte) = input.first() else {
                return Ok(());
            };
            self.input = if *byte == b'[' {
                Input::Done(0)
            } else {
                Input::Json
            };
        }
        match &mut self.input {
            Input::Done(offset) => {
                if !Self::DONE[*offset..].starts_with(input) {
                    return Err(JsonDecodeError::InvalidToken.into());
                }
                *offset += input.len();
                Ok(())
            }
            Input::Json => Ok(self
                .chunk
                .push(&mut self.json, &mut self.text, input, false)?),
            Input::Unknown => unreachable!(),
        }
    }

    pub(super) fn seal(&mut self) -> Result<bool, JsonDecodeError> {
        let done = match self.input {
            Input::Done(size) if size == Self::DONE.len() => true,
            Input::Json => {
                self.chunk.push(&mut self.json, &mut self.text, &[], true)?;
                false
            }
            _ => return Err(JsonDecodeError::IncompleteToken),
        };
        self.sealed = true;
        Ok(done)
    }

    pub(super) fn component(
        &self,
    ) -> Result<DecoderStatus<SSETextResponseComponent<&str>>, SseResponseDecodeError> {
        use SseResponseDecodeError::InvalidChunk;
        let c = &self.chunk;
        let get = |range: Range<usize>| &self.text[range];
        let optional = |range: &Option<Range<usize>>| range.clone().map(get);
        let choices = match &c.choices {
            Some(choices) => Chunk::map_choices(choices.clone(), get),
            None if c.error.is_some() => Collection::Owned(Vec::new()),
            None => return Err(InvalidChunk("missing choices")),
        };
        Ok(DecoderStatus::Component(
            SSETextResponseComponent::from_chunk(
                ResponseMetadata {
                    id: optional(&c.id).ok_or(InvalidChunk("missing id"))?,
                    model: optional(&c.model).ok_or(InvalidChunk("missing model"))?,
                    created: Some(c.created.ok_or(InvalidChunk("missing created"))?),
                    provider: optional(&c.provider),
                    system_fingerprint: optional(&c.fingerprint),
                    service_tier: optional(&c.tier),
                    incomplete: None,
                },
                choices,
                c.usage.clone().map(|usage| usage.map_text(get)),
                c.error.clone().map(|error| error.map_text(get)),
            ),
        ))
    }
}

impl Chunk {
    fn map_choices<S, T>(
        choices: StreamChoices<S>,
        mut convert: impl FnMut(S) -> T,
    ) -> StreamChoices<T> {
        match choices {
            Collection::View(view) => Collection::View(view.retain_validated(convert)),

            Collection::Single(choice) => {
                Collection::Single(choice.map_output(TextDelta::map_text, &mut convert))
            }
            Collection::Owned(choices) => Collection::Owned(
                choices
                    .into_iter()
                    .map(|choice| choice.map_output(TextDelta::map_text, &mut convert))
                    .collect(),
            ),
        }
    }

    fn push(
        &mut self,
        json: &mut JsonContainer,
        text: &mut RetainedText,
        mut input: &[u8],
        eof: bool,
    ) -> Result<(), JsonDecodeError> {
        use JsonToken as T;
        loop {
            let source = input;
            if let Some(field) = self.pending {
                match json.advance_value(&mut input, eof)? {
                    DecoderStatus::NeedInput => return Ok(()),
                    DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                    DecoderStatus::Component(()) => {}
                }
                match field {
                    Field::Choices => {
                        let ChoicesWire(choices) = json.deserialize_current(source)?;
                        self.choices = Some(Self::map_choices(choices, |value| text.push(value)));
                    }
                    Field::Usage => {
                        let usage =
                            ResponseUsage::from(json.deserialize_current::<UsageWire<'_>>(source)?);
                        self.usage = Some(usage.map_text(|value| text.push(value)));
                    }
                    Field::Error => {
                        let error =
                            ResponseError::from(json.deserialize_current::<ErrorWire<'_>>(source)?);
                        self.error = Some(error.map_text(|value| text.push(value)));
                    }
                }
                self.pending = None;
                continue;
            }
            match json.advance(&mut input, eof)? {
                DecoderStatus::NeedInput => return Ok(()),
                DecoderStatus::Finished if self.closed => return Ok(()),
                DecoderStatus::Finished => return Err(JsonDecodeError::IncompleteToken),
                DecoderStatus::Component(()) => {}
            }
            let token = json.current(source)?;
            if crate::json::JsonToken::skip_nested(&mut self.skip, &token) {
                continue;
            }
            let field = match token {
                T::ObjectStart(None) if !self.open => {
                    self.open = true;
                    continue;
                }
                _ if !self.open || self.closed => return Err(JsonDecodeError::InvalidToken),
                T::ObjectEnd => {
                    self.closed = true;
                    continue;
                }
                T::ArrayStart(Some("choices")) => Field::Choices,
                T::ObjectStart(Some("usage")) => Field::Usage,
                T::ObjectStart(Some("error")) => Field::Error,
                _ => {
                    match token {
                        T::ValueString(Some("id"), value) => self.id = Some(text.push(value)),
                        T::ValueString(Some("model"), value) => self.model = Some(text.push(value)),
                        T::ValueString(Some("provider"), value) => {
                            self.provider = Some(text.push(value))
                        }
                        T::ValueString(Some("system_fingerprint"), value) => {
                            self.fingerprint = Some(text.push(value))
                        }
                        T::ValueString(Some("service_tier"), value) => {
                            self.tier = Some(text.push(value))
                        }
                        T::ValueNumber(Some("created"), value) => {
                            self.created =
                                Some(value.as_u64().ok_or(JsonDecodeError::InvalidToken)?)
                        }
                        T::ValueString(Some("object"), "chat.completion.chunk")
                        | T::ValueNull(Some(
                            "object" | "choices" | "usage" | "error" | "provider"
                            | "system_fingerprint" | "service_tier",
                        )) => {}
                        token
                            if matches!(
                                token.key(),
                                Some(
                                    "id" | "model"
                                        | "created"
                                        | "object"
                                        | "choices"
                                        | "usage"
                                        | "error"
                                        | "provider"
                                        | "system_fingerprint"
                                        | "service_tier"
                                )
                            ) =>
                        {
                            return Err(JsonDecodeError::InvalidToken);
                        }
                        T::ObjectStart(_) | T::ArrayStart(_) => self.skip = 1,
                        _ => {}
                    }
                    continue;
                }
            };
            json.enter_value()?;
            self.pending = Some(field);
        }
    }
}

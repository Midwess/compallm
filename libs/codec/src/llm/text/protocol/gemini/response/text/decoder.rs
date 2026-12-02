use super::super::wire::{Candidate, Error, Usage};
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::JsonToken;
use crate::llm::text::component::{ResponseMetadata, TextResponseComponent};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::text::decoder::{RetainedText, Step, TextResponseReader};
use std::ops::Range;

#[derive(Clone, Copy)]
enum Field {
    Candidate,
    Usage,
    Error,
}

pub struct GeminiTextResponseDecoder {
    reader: TextResponseReader<Field>,
    state: DecodeState,
    text: RetainedText,
    id: Option<Range<usize>>,
    model: Option<Range<usize>>,
    usage: bool,
    error: bool,
    candidates: bool,
    pending_choice: Option<usize>,
}

impl Default for GeminiTextResponseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl GeminiTextResponseDecoder {
    pub(in crate::llm::text::protocol::gemini::response) fn reset(&mut self) {
        self.reader.reset();
        self.state = DecodeState::default();
        self.text.clear();
        self.id = None;
        self.model = None;
        self.usage = false;
        self.error = false;
        self.candidates = false;
        self.pending_choice = None;
    }

    pub fn new() -> Self {
        Self {
            reader: TextResponseReader::new(),
            state: DecodeState::default(),
            text: RetainedText::default(),
            id: None,
            model: None,
            usage: false,
            error: false,
            candidates: false,
            pending_choice: None,
        }
    }
}

impl Decoder for GeminiTextResponseDecoder {
    type Component<'a> = TextResponseComponent<&'a str>;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use TextResponseComponent as C;
        self.state.begin(DecoderError::InvalidState)?;
        if let Some(consumed) = self.pending_choice.take() {
            let source = *input;
            *input = source.get(consumed..).ok_or(DecoderError::InvalidState)?;
            let mut candidate = self.reader.deserialize_current::<Candidate<'_>>(source)?;
            candidate.finish_reason = None;
            self.state.succeeded();
            return Ok(DecoderStatus::Component(C::Choice(
                candidate.try_into().map_err(DecoderError::InvalidInput)?,
            )));
        }
        let (field, source) = loop {
            let (step, source) = self.reader.advance(input, eof)?;
            match step {
                Step::NeedInput => {
                    self.state.succeeded();
                    return Ok(DecoderStatus::NeedInput);
                }
                Step::Finished if self.reader.closed() => {
                    self.state.succeeded();
                    return Ok(DecoderStatus::Finished);
                }
                Step::Finished => return Err(DecoderError::IncompleteInput),
                Step::Closed if self.error || (self.id.is_none() && self.model.is_none()) => {}
                Step::Closed => {
                    let metadata = ResponseMetadata {
                        id: self.id.clone().map_or("", |r| &self.text[r]),
                        model: self.model.clone().map_or("", |r| &self.text[r]),
                        created: None,
                        provider: None,
                        system_fingerprint: None,
                        service_tier: None,
                        incomplete: None,
                    };
                    self.state.succeeded();
                    return Ok(DecoderStatus::Component(C::Metadata(metadata)));
                }
                Step::Value(field) => break (field, source),
                Step::Field => match self.reader.current(source)? {
                    JsonToken::ArrayStart(Some("candidates"))
                        if !self.candidates && !self.error =>
                    {
                        self.candidates = true;
                        self.reader.capture(Field::Candidate, true)?;
                    }
                    JsonToken::ObjectStart(Some("usageMetadata")) if !self.usage && !self.error => {
                        self.usage = true;
                        self.reader.capture(Field::Usage, false)?;
                    }
                    JsonToken::ObjectStart(Some("error"))
                        if !self.error
                            && !self.candidates
                            && !self.usage
                            && self.id.is_none()
                            && self.model.is_none() =>
                    {
                        self.error = true;
                        self.reader.capture(Field::Error, false)?;
                    }
                    JsonToken::ValueString(Some("responseId"), value)
                        if self.id.is_none() && !self.error =>
                    {
                        self.id = Some(self.text.push(value))
                    }
                    JsonToken::ValueString(Some("modelVersion"), value)
                        if self.model.is_none() && !self.error =>
                    {
                        self.model = Some(self.text.push(value))
                    }
                    token
                        if matches!(
                            token.key(),
                            Some(
                                "candidates"
                                    | "usageMetadata"
                                    | "error"
                                    | "responseId"
                                    | "modelVersion"
                            )
                        ) =>
                    {
                        return Err(DecoderError::InvalidInput("invalid Gemini response field"));
                    }
                    JsonToken::ObjectStart(_) | JsonToken::ArrayStart(_) => {
                        self.reader.skip_container()
                    }
                    _ => {}
                },
            }
        };
        let component = match field {
            Field::Candidate => {
                let choice: crate::llm::text::component::ResponseChoice<_, _> = self
                    .reader
                    .deserialize_current::<Candidate<'_>>(source)?
                    .try_into()
                    .map_err(DecoderError::InvalidInput)?;
                if choice.native_finish_reason.is_some() {
                    self.pending_choice = Some(source.len() - input.len());
                    *input = source;
                    C::FinishReason {
                        scope: crate::llm::text::component::ResponseScope::Choice(choice.index),
                        normalized: choice.finish_reason,
                        native: choice.native_finish_reason,
                    }
                } else {
                    C::Choice(choice)
                }
            }
            Field::Usage => C::Usage(self.reader.deserialize_current::<Usage>(source)?.into()),
            Field::Error => C::Error(self.reader.deserialize_current::<Error<'_>>(source)?.into()),
        };
        self.state.succeeded();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.state.finish(
            self.reader.closed() && self.pending_choice.is_none(),
            DecoderError::InvalidState,
            DecoderError::IncompleteInput,
        )?;
        Ok(self.reader.finish()?)
    }
}

use super::super::wire::{Candidate, Error, PromptFeedback, Usage, has_billable_grounding};
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::{JsonToken, JsonView};
use crate::llm::text::component::{ResponseMetadata, ResponseScope, TextResponseComponent};
use crate::llm::text::response::DecodeState;
use crate::llm::text::response::text::decoder::{RetainedText, Step, TextResponseReader};
use std::ops::Range;

#[derive(Clone, Copy)]
enum Field {
    Candidate,
    Usage,
    Error,
    PromptFeedback,
}

/// The component to emit after the response object closes.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Closing {
    #[default]
    Idle,
    BlockedFinish,
    BlockedChoice,
    Metadata,
}

struct BlockedPrompt {
    reason: Range<usize>,
    feedback: JsonView<Range<usize>>,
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
    grounded: bool,
    pending_choice: Option<usize>,
    answered: bool,
    blocked: Option<BlockedPrompt>,
    closing: Closing,
}

impl Default for GeminiTextResponseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl GeminiTextResponseDecoder {
    pub(in crate::llm::text::protocol::gemini::response) fn reset(&mut self) {
        // `grounded` covers the whole stream, because usage can follow in a later event.
        self.reader.reset();
        self.state = DecodeState::default();
        self.text.clear();
        self.id = None;
        self.model = None;
        self.usage = false;
        self.error = false;
        self.candidates = false;
        self.pending_choice = None;
        self.answered = false;
        self.blocked = None;
        self.closing = Closing::Idle;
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
            grounded: false,
            pending_choice: None,
            answered: false,
            blocked: None,
            closing: Closing::Idle,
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
            match (self.closing, &self.blocked) {
                (Closing::BlockedFinish, Some(blocked)) => {
                    self.closing = Closing::BlockedChoice;
                    self.state.succeeded();
                    return Ok(DecoderStatus::Component(C::FinishReason {
                        scope: ResponseScope::Choice(0),
                        normalized: Some("content_filter"),
                        native: Some(&self.text[blocked.reason.clone()]),
                    }));
                }
                (Closing::BlockedChoice, Some(blocked)) => {
                    self.closing = Closing::Metadata;
                    self.state.succeeded();
                    let feedback = blocked.feedback.clone().map_text(|r| &self.text[r]);
                    return Ok(DecoderStatus::Component(C::Choice(feedback.into())));
                }
                (Closing::Metadata, _) => {
                    self.closing = Closing::Idle;
                    if self.id.is_some() || self.model.is_some() {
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
                }
                _ => {}
            }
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
                Step::Closed if self.error => {}
                Step::Closed if self.blocked.is_some() && !self.answered => {
                    self.closing = Closing::BlockedFinish;
                }
                Step::Closed => self.closing = Closing::Metadata,
                Step::Value(Field::PromptFeedback) => {
                    let feedback = self
                        .reader
                        .deserialize_current::<PromptFeedback<'_>>(source)?;
                    if let Some(reason) = feedback.block_reason {
                        let reason = self.text.push(reason);
                        let view = self.reader.view_current(source)?;
                        self.blocked = Some(BlockedPrompt {
                            reason,
                            feedback: view.map_text(|value| self.text.push(value)),
                        });
                    }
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
                    JsonToken::ObjectStart(Some("promptFeedback"))
                        if self.blocked.is_none() && !self.error =>
                    {
                        self.reader.capture(Field::PromptFeedback, false)?;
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
                self.answered = true;
                let choice: crate::llm::text::component::ResponseChoice<_, _> = self
                    .reader
                    .deserialize_current::<Candidate<'_>>(source)?
                    .try_into()
                    .map_err(DecoderError::InvalidInput)?;
                self.grounded |= has_billable_grounding(choice.output.gemini_grounding.as_deref());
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
            Field::Usage => C::Usage(
                (
                    self.reader.deserialize_current::<Usage>(source)?,
                    self.grounded,
                )
                    .into(),
            ),
            Field::PromptFeedback => return Err(DecoderError::InvalidState),
            Field::Error => C::Error(self.reader.deserialize_current::<Error<'_>>(source)?.into()),
        };
        self.state.succeeded();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.state.finish(
            self.reader.closed() && self.pending_choice.is_none() && self.closing == Closing::Idle,
            DecoderError::InvalidState,
            DecoderError::IncompleteInput,
        )?;
        Ok(self.reader.finish()?)
    }
}

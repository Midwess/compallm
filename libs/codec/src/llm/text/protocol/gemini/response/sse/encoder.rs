use super::super::output::{PartOutput, finish_reason};
use super::super::wire::{Candidate, Error, Usage};
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{
    GeminiGrounding, ResponseChoice, SSETextResponseComponent, TextDelta,
};
use crate::llm::text::response::{BufferedEncoder, CallQueue, Few, Finish, Output};
use serde::Serialize;

/// Writes Gemini chunks as the components arrive, with each tool call held until it is whole.
#[derive(Default)]
pub struct GeminiSseResponseEncoder {
    output: Output,
    candidates: Few<CandidateState>,
    usage: bool,
    provider_error: bool,
}

#[derive(Default)]
struct CandidateState {
    index: u32,
    calls: CallQueue,
    refused: bool,
    finished: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Chunk<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    response_id: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    model_version: &'a str,
    #[serde(skip_serializing_if = "Few::is_empty")]
    candidates: Few<Candidate<'a, Few<PartOutput<'a>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_feedback: Option<JsonView<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_metadata: Option<Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Error<'a>>,
}

impl CandidateState {
    fn complete_calls<'p>(
        &mut self,
        flush: bool,
        finish: Option<Finish>,
    ) -> Result<Few<PartOutput<'p>>, EncoderError> {
        let mut parts = Few::new();
        while let Some(call) = self.calls.next_call(flush) {
            parts.push(PartOutput::call(
                &call.name,
                (!call.generated_id).then_some(&*call.id),
                Some(call.object(finish)?),
                call.signature.as_deref(),
            ));
        }
        Ok(parts)
    }

    fn read<'a, S: AsRef<str>>(
        &mut self,
        choice: &'a ResponseChoice<TextDelta<S>, S>,
    ) -> Result<Candidate<'a, Few<PartOutput<'a>>>, EncoderError> {
        let delta = &choice.output;
        delta.require_text()?;
        self.refused |= !delta.refusal().is_empty();
        let finish = Finish::of(choice).map(|finish| finish.with_refusal(self.refused));
        // Text that follows a call ends it.
        let reasoning = delta.reasoning()?;
        let other = !reasoning.is_empty() || !delta.text()?.is_empty() || self.refused;
        let earlier = self.complete_calls(other, finish)?;
        self.calls.push(delta)?;
        let calls = self.complete_calls(finish.is_some(), finish)?;
        let mut parts = PartOutput::arrange(
            delta.content.as_ref(),
            delta
                .gemini_grounding
                .as_ref()
                .map_or(&[], |grounding| grounding.text_part_indices.as_slice()),
            reasoning,
            delta.refusal(),
            calls,
        )?;
        if !earlier.is_empty() {
            parts.insert_many(0, earlier);
        }
        self.finished |= finish.is_some();
        let native = choice.native_finish_reason.as_ref().map(AsRef::as_ref);
        Ok(Candidate::output(
            choice.index,
            parts,
            finish.map(|finish| finish_reason(finish, native)),
            delta.gemini_grounding.as_deref(),
        ))
    }
}

impl GeminiSseResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&mut self, index: u32) -> &mut CandidateState {
        let position = self
            .candidates
            .iter()
            .position(|candidate| candidate.index == index)
            .unwrap_or_else(|| {
                self.candidates.push(CandidateState {
                    index,
                    ..Default::default()
                });
                self.candidates.len() - 1
            });
        &mut self.candidates[position]
    }

    fn component<S: AsRef<str>>(
        &mut self,
        component: &SSETextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        if self.provider_error {
            return Err(EncoderError::InvalidState);
        }
        if let Some(error) = component.error() {
            self.provider_error = true;
            let chunk = Chunk {
                error: Some(error.into()),
                ..Default::default()
            };
            return self.output.event(None, &chunk);
        }
        let metadata = component.metadata();
        let mut chunk = Chunk {
            response_id: metadata.id.as_ref(),
            model_version: metadata.model.as_ref(),
            usage_metadata: component.usage().map(Usage::from),
            ..Default::default()
        };
        self.usage |= chunk.usage_metadata.is_some();
        for choice in component.typed_choices()? {
            if let Some(feedback) = choice
                .output
                .gemini_grounding
                .as_ref()
                .and_then(|grounding| grounding.prompt_feedback.as_ref())
            {
                self.state(choice.index).finished = true;
                chunk.prompt_feedback = Some(feedback.borrowed());
                continue;
            }
            let candidate = self.state(choice.index).read(choice)?;
            if !candidate.is_empty() {
                chunk.candidates.push(candidate);
            }
        }
        if matches!(component, SSETextResponseComponent::Completed { .. })
            && !self.state(0).finished
        {
            let finish = metadata
                .incomplete
                .as_ref()
                .map_or(Finish::Stop, Finish::from);
            let state = self.state(0);
            let finish = finish.with_refusal(state.refused);
            state.finished = true;
            chunk.candidates.push(Candidate::output(
                0,
                state.complete_calls(true, Some(finish))?,
                Some(finish_reason(finish, None)),
                None::<&GeminiGrounding<&str>>,
            ));
        }
        if chunk.candidates.is_empty()
            && chunk.prompt_feedback.is_none()
            && chunk.usage_metadata.is_none()
        {
            return Ok(());
        }
        self.output.event(None, &chunk)
    }

    fn finalize(&mut self) -> Result<(), EncoderError> {
        // Gemini itself can end a stream with usage and no finish reason.
        let ended = self.candidates.iter().any(|candidate| candidate.finished);
        if self.provider_error || ended || self.usage {
            Ok(())
        } else {
            Err(EncoderError::IncompleteInput)
        }
    }
}

impl<S: AsRef<str>> BufferedEncoder<SSETextResponseComponent<S>> for GeminiSseResponseEncoder {
    fn output(&mut self) -> &mut Output {
        &mut self.output
    }

    fn encode(&mut self, component: &SSETextResponseComponent<S>) -> Result<(), EncoderError> {
        self.component(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.finalize()
    }
}

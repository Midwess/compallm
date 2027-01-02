use super::super::output::{PartOutput, finish_reason};
use super::super::wire::{Candidate, Error, Usage};
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{ReasoningDetailContent, TextResponseComponent};
use crate::llm::text::response::{
    BufferedEncoder, Choice, CompletedResponse, Few, Finish, Output, object_arguments,
};
use serde::Serialize;

/// Writes one Gemini response after the whole response is known.
#[derive(Default)]
pub struct GeminiTextResponseEncoder {
    output: Output,
    response: CompletedResponse,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Document<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    response_id: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    model_version: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    candidates: Vec<Candidate<'a, Few<PartOutput<'a>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_feedback: Option<JsonView<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_metadata: Option<Usage>,
}

#[derive(Serialize)]
struct ErrorDocument<'a> {
    error: Error<'a>,
}

impl GeminiTextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn document(&mut self) -> Result<(), EncoderError> {
        let (summary, choices) = self.response.take();
        if let Some(error) = &summary.error {
            return self.output.json(&ErrorDocument {
                error: error.into(),
            });
        }
        if choices.is_empty() {
            return Err(EncoderError::IncompleteInput);
        }
        let metadata = summary.metadata.unwrap_or_default();
        let prompt_feedback = choices
            .iter()
            .find_map(|choice| choice.output.prompt_feedback());
        self.output.json(&Document {
            response_id: &metadata.id,
            model_version: &metadata.model,
            candidates: choices
                .iter()
                .filter(|choice| choice.output.prompt_feedback().is_none())
                .map(candidate)
                .collect::<Result<_, _>>()?,
            prompt_feedback: prompt_feedback.map(JsonView::borrowed),
            usage_metadata: summary.usage.as_ref().map(Usage::from),
        })
    }
}

fn candidate(choice: &Choice) -> Result<Candidate<'_, Few<PartOutput<'_>>>, EncoderError> {
    let output = &choice.output;
    if output.audio.is_some() {
        return Err(EncoderError::Unsupported("audio output"));
    }
    let refusal = output.refusal.as_deref().unwrap_or_default();
    let finish = Finish::of(choice).map(|finish| finish.with_refusal(!refusal.is_empty()));
    let signatures = output.owned_call_signatures();
    let calls = (0..)
        .zip(output.owned_calls()?)
        .map(|(index, call)| {
            if call.function.name.is_empty() {
                return Err(EncoderError::InvalidInput("tool call without a name"));
            }
            let arguments = call.function.arguments.as_ref();
            let arguments = (!arguments.trim().is_empty())
                .then(|| object_arguments(arguments, finish))
                .transpose()?;
            let signature = signatures
                .iter()
                .find(|detail| detail.index == Some(index))
                .and_then(|detail| match &detail.content {
                    ReasoningDetailContent::Encrypted { data } => Some(data.as_str()),
                    _ => None,
                });
            let id = Some(call.id.as_str()).filter(|id| !id.is_empty());
            Ok(PartOutput::call(
                &call.function.name,
                id,
                arguments,
                signature,
            ))
        })
        .collect::<Result<_, _>>()?;
    let parts = PartOutput::arrange(
        output.message.content.as_ref(),
        output
            .gemini_grounding
            .as_ref()
            .map_or(&[], |grounding| grounding.text_part_indices.as_slice()),
        output.reasoning()?,
        refusal,
        calls,
    )?;
    Ok(Candidate::output(
        choice.index,
        parts,
        finish.map(|finish| finish_reason(finish, choice.native_finish_reason.as_deref())),
        output.gemini_grounding.as_deref(),
    ))
}

impl<S: AsRef<str> + Clone> BufferedEncoder<TextResponseComponent<S>>
    for GeminiTextResponseEncoder
{
    fn output(&mut self) -> &mut Output {
        &mut self.output
    }

    fn encode(&mut self, component: &TextResponseComponent<S>) -> Result<(), EncoderError> {
        self.response.push(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.document()
    }
}

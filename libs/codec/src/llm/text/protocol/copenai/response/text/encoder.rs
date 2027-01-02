use super::super::wire::{ErrorOutput, UsageOutput};
use super::component::ChoiceOutput;
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{Collection, Content, ReasoningDetail, TextResponseComponent};
use crate::llm::text::protocol::gemini::CALL_SIGNATURE;
use crate::llm::text::response::{
    BufferedEncoder, Choice, Citation, CompletedResponse, Finish, Output, unique_id,
};
use serde::Serialize;

/// Writes one Chat completion after the whole response is known.
#[derive(Default)]
pub struct CompatibleOpenAITextResponseEncoder {
    output: Output,
    response: CompletedResponse,
}

#[derive(Serialize)]
struct Document<'a> {
    id: &'a str,
    object: &'static str,
    created: Option<u64>,
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_fingerprint: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<&'a str>,
    choices: Vec<ChoiceOutput<'a, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<UsageOutput<'a, String>>,
}

#[derive(Serialize)]
struct ErrorDocument<'a> {
    error: ErrorOutput<'a, String>,
}

impl CompatibleOpenAITextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn document(&mut self) -> Result<(), EncoderError> {
        let (summary, mut choices) = self.response.take();
        if let Some(error) = &summary.error {
            return self.output.json(&ErrorDocument {
                error: ErrorOutput(error),
            });
        }
        let mut metadata = summary.metadata.ok_or(EncoderError::IncompleteInput)?;
        metadata.complete("chatcmpl-");
        for choice in &mut choices {
            to_chat(choice)?;
        }
        self.output.json(&Document {
            id: &metadata.id,
            object: "chat.completion",
            created: metadata.created,
            model: &metadata.model,
            provider: metadata.provider.as_deref(),
            system_fingerprint: metadata.system_fingerprint.as_deref(),
            service_tier: metadata.service_tier.as_deref(),
            choices: choices.iter().map(ChoiceOutput::new).collect(),
            usage: summary.usage.as_ref().map(UsageOutput),
        })
    }
}

/// Fills in the fields that Chat clients read.
fn to_chat(choice: &mut Choice) -> Result<(), EncoderError> {
    let output = &mut choice.output;
    if output.annotations.is_none() {
        output.annotations =
            Citation::chat_annotations(&output.citations())?.map(JsonView::from_validated);
    }
    let message = &mut output.message;
    message.content = Some(match message.content.take() {
        None => Content::Null,
        Some(content @ (Content::Null | Content::Text(_))) => content,
        Some(content) => Content::Text(content.joined_text()?.into_owned()),
    });
    let mut ids = Vec::new();
    let calls = match &mut message.tool_calls {
        Some(Collection::Single(call)) => std::slice::from_mut(call),
        Some(Collection::Owned(calls)) => calls,
        _ => &mut [],
    };
    for call in calls {
        if call.id.is_empty() {
            call.id = unique_id("call_");
        }
        ids.push(call.id.clone());
    }
    for detail in match &mut message.reasoning_details {
        Some(Collection::Single(detail)) => std::slice::from_mut(detail),
        Some(Collection::Owned(details)) => details,
        _ => &mut [],
    } {
        if detail.format.as_deref() == Some(CALL_SIGNATURE) {
            detail.id = detail
                .index
                .and_then(|index| ids.get(index as usize).cloned());
        }
    }
    let finish = Finish::of(choice).unwrap_or(Finish::Stop).with_calls(
        choice
            .output
            .message
            .tool_calls
            .as_ref()
            .is_some_and(|calls| !calls.is_empty()),
    );
    choice.finish_reason = Some(finish.name().to_owned());
    if choice.output.message.reasoning.is_none()
        && choice.output.message.reasoning_content.is_none()
    {
        let text: String = choice
            .output
            .owned_reasoning()?
            .iter()
            .filter_map(ReasoningDetail::text)
            .collect();
        choice.output.message.reasoning_content = Some(text).filter(|text| !text.is_empty());
    }
    Ok(())
}

impl<S: AsRef<str> + Clone> BufferedEncoder<TextResponseComponent<S>>
    for CompatibleOpenAITextResponseEncoder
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

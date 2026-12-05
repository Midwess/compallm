use super::super::parts::{Items, OutputParts, Parts};
use crate::llm::text::component::{
    GeminiGrounding, ResponseChoice, ResponseError, ResponseMessage, ResponseUsage, Role, TextDelta,
};
use serde::{Deserialize, Serialize};

impl Candidate<'_, OutputParts<'_>> {
    pub(super) fn gemini_finish(reason: &str) -> &'static str {
        match reason {
            "stop" => "STOP",
            "length" => "MAX_TOKENS",
            "content_filter" => "SAFETY",
            _ => "OTHER",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(
    rename_all = "camelCase",
    bound(deserialize = "P: Deserialize<'de>, 'de: 'a")
)]
pub(super) struct Candidate<'a, P = Parts<'a, true>> {
    #[serde(default)]
    pub(super) index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) content: Option<ModelContent<P>>,
    #[serde(
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::optional_text",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) finish_reason: Option<&'a str>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    grounding_metadata: Option<crate::json::JsonView<&'a str>>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    citation_metadata: Option<crate::json::JsonView<&'a str>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum ModelRole {
    Model,
}

#[derive(Deserialize, Serialize)]
pub(super) struct ModelContent<P> {
    role: ModelRole,
    parts: P,
}

impl<'a> TryFrom<Candidate<'a>> for ResponseChoice<ResponseMessage<&'a str>, &'a str> {
    type Error = &'static str;

    fn try_from(mut value: Candidate<'a>) -> Result<Self, Self::Error> {
        let text_part_indices = value
            .content
            .as_mut()
            .map(|content| content.parts.take_content_indices())
            .unwrap_or_default();
        let message = (
            Role::Assistant,
            value
                .content
                .map(|content| content.parts)
                .unwrap_or_default(),
        )
            .try_into()?;
        Ok(Self {
            index: value.index,
            finish_reason: value.finish_reason.map(|reason| match reason {
                "STOP" => "stop",
                "MAX_TOKENS" => "length",
                "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => {
                    "content_filter"
                }
                _ => reason,
            }),
            native_finish_reason: value.finish_reason,
            logprobs: None,
            output: ResponseMessage {
                id: None,
                incomplete: false,
                refusal: None,
                audio: None,
                annotations: None,
                gemini_grounding: GeminiGrounding {
                    grounding_metadata: value.grounding_metadata,
                    citation_metadata: value.citation_metadata,
                    text_part_indices,
                },
                message,
            },
        })
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a ResponseChoice<ResponseMessage<S>, S>>
    for Candidate<'a, OutputParts<'a>>
{
    type Error = crate::encoder::EncoderError;

    fn try_from(value: &'a ResponseChoice<ResponseMessage<S>, S>) -> Result<Self, Self::Error> {
        let message = &value.output.message;
        if message.role != Role::Assistant
            || message.tool_call_id.is_some()
            || message.reasoning.is_some()
            || message.reasoning_content.is_some()
            || value.output.id.is_some()
            || value.output.incomplete
            || value.output.refusal.is_some()
            || value.logprobs.is_some()
        {
            return Err(Self::Error::Unsupported("Gemini text candidate metadata"));
        }
        let mut candidate = Self::from_parts(
            value,
            OutputParts::try_from(message)
                .map_err(|()| Self::Error::Unsupported("Gemini candidate parts"))?,
        )?;
        candidate.set_grounding(&value.output.gemini_grounding);
        Ok(candidate)
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a ResponseChoice<TextDelta<S>, S>>
    for Candidate<'a, OutputParts<'a>>
{
    type Error = crate::encoder::EncoderError;

    fn try_from(value: &'a ResponseChoice<TextDelta<S>, S>) -> Result<Self, Self::Error> {
        let delta = &value.output;
        if !matches!(delta.role, None | Some(Role::Assistant))
            || delta.content_index.is_some()
            || delta.citation.is_some()
            || delta.refusal.is_some()
            || delta.reasoning.is_some()
            || delta.reasoning_content.is_some()
            || value.logprobs.is_some()
        {
            return Err(Self::Error::Unsupported("Gemini text delta metadata"));
        }
        let unsupported = || Self::Error::Unsupported("Gemini delta parts");
        let calls = match &delta.tool_calls {
            None => &[][..],
            Some(crate::llm::text::component::Collection::Single(call)) => {
                std::slice::from_ref(call)
            }
            Some(crate::llm::text::component::Collection::Owned(calls)) => calls,
            _ => return Err(unsupported()),
        };
        let mut descriptors = Items::default();
        for (index, call) in calls.iter().enumerate() {
            if usize::try_from(call.index).ok() != Some(index) {
                return Err(unsupported());
            }
            descriptors.push((
                call.name.as_ref().ok_or_else(unsupported)?.as_ref(),
                call.id.as_ref().map(AsRef::as_ref),
                call.arguments.as_ref().map(AsRef::as_ref),
            ));
        }
        let parts = OutputParts::model(
            &delta.content,
            delta.reasoning_details.as_ref(),
            descriptors,
        )
        .map_err(|()| unsupported())?;
        let mut candidate = Self::from_parts(value, parts)?;
        candidate.set_grounding(&delta.gemini_grounding);
        Ok(candidate)
    }
}

impl<'a> Candidate<'a, OutputParts<'a>> {
    fn set_grounding<S: AsRef<str>>(&mut self, grounding: &'a GeminiGrounding<S>) {
        if let Some(content) = &mut self.content {
            content.parts.set_text_indices(&grounding.text_part_indices);
        }
        self.grounding_metadata = grounding
            .grounding_metadata
            .as_ref()
            .map(crate::json::JsonView::borrowed);
        self.citation_metadata = grounding
            .citation_metadata
            .as_ref()
            .map(crate::json::JsonView::borrowed);
    }

    fn from_parts<S: AsRef<str>, T>(
        value: &'a ResponseChoice<T, S>,
        parts: OutputParts<'a>,
    ) -> Result<Self, crate::encoder::EncoderError> {
        let content = parts.has_parts().then_some(ModelContent {
            role: ModelRole::Model,
            parts,
        });
        let finish_reason = value
            .native_finish_reason
            .as_ref()
            .map(AsRef::as_ref)
            .or_else(|| {
                value
                    .finish_reason
                    .as_ref()
                    .map(|reason| Candidate::gemini_finish(reason.as_ref()))
            });
        Ok(Self {
            index: value.index,
            content,
            finish_reason,
            grounding_metadata: None,
            citation_metadata: None,
        })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Usage {
    #[serde(default)]
    prompt_token_count: u64,
    #[serde(default)]
    candidates_token_count: u64,
    total_token_count: u64,
}

impl From<Usage> for ResponseUsage<&str> {
    fn from(value: Usage) -> Self {
        Self {
            prompt_tokens: value.prompt_token_count,
            completion_tokens: value.candidates_token_count,
            total_tokens: value.total_token_count,
            cost: None,
            is_byok: None,
            prompt_tokens_details: None,
            completion_tokens_details: None,
            timing: Default::default(),
            cost_details: None,
        }
    }
}

impl<S> From<&ResponseUsage<S>> for Usage {
    fn from(value: &ResponseUsage<S>) -> Self {
        Self {
            prompt_token_count: value.prompt_tokens,
            candidates_token_count: value.completion_tokens,
            total_token_count: value.total_tokens,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct Error<'a> {
    code: u32,
    #[serde(borrow, deserialize_with = "compallm_serde_rules::borrowed::text")]
    message: &'a str,
}

impl<'a> From<Error<'a>> for ResponseError<&'a str> {
    fn from(value: Error<'a>) -> Self {
        Self {
            code: value.code,
            message: value.message,
            metadata: None,
        }
    }
}

impl<'a, S: AsRef<str>> From<&'a ResponseError<S>> for Error<'a> {
    fn from(value: &'a ResponseError<S>) -> Self {
        Self {
            code: value.code,
            message: value.message.as_ref(),
        }
    }
}

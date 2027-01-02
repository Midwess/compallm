use super::super::parts::Parts;
use super::output::PartOutput;
use crate::json::JsonView;
use crate::llm::text::component::{
    CompletionTokensDetails, GeminiGrounding, LongCacheWrites, Message, PromptTokensDetails,
    ResponseChoice, ResponseError, ResponseMessage, ResponseUsage, Role,
};
use crate::llm::text::response::Few;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(
    rename_all = "camelCase",
    bound(deserialize = "P: Deserialize<'de> + Default, 'de: 'a")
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

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum ModelRole {
    #[default]
    Model,
}

/// Gemini leaves out the role and parts when the limit is reached before any output.
#[derive(Deserialize, Serialize)]
#[serde(bound(deserialize = "P: Deserialize<'de> + Default"))]
pub(super) struct ModelContent<P> {
    #[serde(default)]
    role: ModelRole,
    #[serde(default)]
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
                    prompt_feedback: None,
                    text_part_indices,
                }
                .boxed(),
                message,
            },
        })
    }
}

impl<'a> Candidate<'a, Few<PartOutput<'a>>> {
    pub(super) fn output<S: AsRef<str>>(
        index: u32,
        parts: Few<PartOutput<'a>>,
        finish_reason: Option<&'a str>,
        grounding: Option<&'a GeminiGrounding<S>>,
    ) -> Self {
        Self {
            index,
            content: (!parts.is_empty()).then_some(ModelContent {
                role: ModelRole::Model,
                parts,
            }),
            finish_reason,
            grounding_metadata: grounding
                .and_then(|grounding| grounding.grounding_metadata.as_ref())
                .map(JsonView::borrowed),
            citation_metadata: grounding
                .and_then(|grounding| grounding.citation_metadata.as_ref())
                .map(JsonView::borrowed),
        }
    }

    /// Whether the candidate has nothing to tell the client.
    pub(super) fn is_empty(&self) -> bool {
        self.content.is_none()
            && self.finish_reason.is_none()
            && self.grounding_metadata.is_none()
            && self.citation_metadata.is_none()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PromptFeedback<'a> {
    #[serde(
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::optional_text",
        default
    )]
    pub(super) block_reason: Option<&'a str>,
}

/// A blocked prompt has no candidate, so an empty choice carries its feedback.
impl<'a> From<JsonView<&'a str>> for ResponseChoice<ResponseMessage<&'a str>, &'a str> {
    fn from(feedback: JsonView<&'a str>) -> Self {
        Self {
            index: 0,
            finish_reason: None,
            native_finish_reason: None,
            logprobs: None,
            output: ResponseMessage {
                id: None,
                incomplete: false,
                refusal: None,
                audio: None,
                annotations: None,
                gemini_grounding: GeminiGrounding {
                    prompt_feedback: Some(feedback),
                    ..Default::default()
                }
                .boxed(),
                message: Message {
                    role: Role::Assistant,
                    content: None,
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning: None,
                    reasoning_content: None,
                    reasoning_details: None,
                },
            },
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::llm::text) struct Usage {
    #[serde(default)]
    prompt_token_count: u64,
    candidates_token_count: Option<u64>,
    total_token_count: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    cached_content_token_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    thoughts_token_count: Option<u64>,
    #[serde(default, skip_serializing)]
    tool_use_prompt_token_count: u64,
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// Whether Google charges a separate fee for the Search or Maps grounding of a response.
pub(super) fn has_billable_grounding(grounding: Option<&GeminiGrounding<&str>>) -> bool {
    let Some(metadata) = grounding.and_then(|grounding| grounding.grounding_metadata.as_ref())
    else {
        return false;
    };
    Usage::is_billable_grounding(metadata.borrowed())
}

impl Usage {
    pub(in crate::llm::text) fn is_billable_grounding(metadata: JsonView<&str>) -> bool {
        // URL context also reports grounding chunks, but without queries.
        let searched = metadata
            .member("webSearchQueries")
            .and_then(JsonView::items)
            .is_some_and(|mut queries| queries.any(|query| query.as_str() != "\"\""));
        searched
            || metadata.member("googleMapsWidgetContextToken").is_some()
            || metadata
                .member("groundingChunks")
                .and_then(JsonView::items)
                .is_some_and(|mut chunks| chunks.any(|chunk| chunk.member("maps").is_some()))
    }
}

/// The flag states whether the response has billable grounding.
impl From<(Usage, bool)> for ResponseUsage<&str> {
    fn from((value, grounded): (Usage, bool)) -> Self {
        let tool_tokens = value.tool_use_prompt_token_count;
        let candidates = value.candidates_token_count.unwrap_or(0);
        // The total covers the prompt, tool use, thoughts, and candidates.
        let output = value.total_token_count.and_then(|total| {
            total
                .checked_sub(value.prompt_token_count)?
                .checked_sub(tool_tokens)
        });
        let reasoning_tokens = value.thoughts_token_count.or_else(|| {
            output?
                .checked_sub(value.candidates_token_count?)
                .filter(|&missing| missing != 0)
        });
        // Some models already count thoughts as candidates.
        let completion_tokens = if output == Some(candidates) {
            candidates
        } else {
            candidates.saturating_add(reasoning_tokens.unwrap_or(0))
        };
        // The grounding fee already covers the tokens that grounding retrieved.
        let (billed_tool_tokens, unbilled_tool_tokens) = if grounded {
            (0, tool_tokens)
        } else {
            (tool_tokens, 0)
        };
        Self {
            prompt_tokens: value.prompt_token_count.saturating_add(billed_tool_tokens),
            completion_tokens,
            total_tokens: 0,
            cost: None,
            is_byok: None,
            // Gemini does not report cache writes, so they stay ordinary input.
            prompt_tokens_details: Some(PromptTokensDetails::Cache {
                cached_tokens: value.cached_content_token_count,
                cache_write_tokens: 0,
                long_writes: LongCacheWrites::default(),
            }),
            completion_tokens_details: reasoning_tokens
                .map(|reasoning_tokens| CompletionTokensDetails::Reasoning { reasoning_tokens }),
            timing: None,
            cost_details: None,
        }
        .with_reported_total(
            value
                .total_token_count
                .map(|total| total.saturating_sub(unbilled_tool_tokens)),
        )
    }
}

impl<S: AsRef<str>> From<&ResponseUsage<S>> for Usage {
    fn from(value: &ResponseUsage<S>) -> Self {
        let thoughts_token_count = value.reasoning_tokens();
        Self {
            prompt_token_count: value.prompt_tokens,
            candidates_token_count: Some(
                value
                    .completion_tokens
                    .saturating_sub(thoughts_token_count.unwrap_or(0)),
            ),
            total_token_count: Some(value.total_tokens),
            cached_content_token_count: value.cached_tokens(),
            thoughts_token_count,
            tool_use_prompt_token_count: 0,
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

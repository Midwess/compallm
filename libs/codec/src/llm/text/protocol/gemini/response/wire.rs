use crate::llm::text::component::{
    Content, Message, ResponseChoice, ResponseError, ResponseMessage, ResponseUsage, Role,
    TextDelta,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Candidate<'a> {
    #[serde(default)]
    pub(super) index: u32,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    pub(super) content: Option<ModelContent<'a>>,
    #[serde(
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::optional_text",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) finish_reason: Option<&'a str>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum ModelRole {
    Model,
}

#[derive(Deserialize, Serialize)]
pub(super) struct ModelContent<'a> {
    role: ModelRole,
    #[serde(borrow)]
    parts: [Part<'a>; 1],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Part<'a> {
    #[serde(borrow, deserialize_with = "compallm_serde_rules::borrowed::text")]
    text: &'a str,
}

impl<'a> From<Candidate<'a>> for ResponseChoice<ResponseMessage<&'a str>, &'a str> {
    fn from(value: Candidate<'a>) -> Self {
        Self {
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
                message: Message {
                    role: Role::Assistant,
                    content: value
                        .content
                        .map(|content| Content::Text(content.parts[0].text)),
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

impl<'a, S: AsRef<str>> TryFrom<&'a ResponseChoice<ResponseMessage<S>, S>> for Candidate<'a> {
    type Error = crate::encoder::EncoderError;

    fn try_from(value: &'a ResponseChoice<ResponseMessage<S>, S>) -> Result<Self, Self::Error> {
        let message = &value.output.message;
        if message.role != Role::Assistant
            || message.tool_calls.is_some()
            || message.tool_call_id.is_some()
            || message.reasoning.is_some()
            || message.reasoning_content.is_some()
            || message.reasoning_details.is_some()
            || value.output.id.is_some()
            || value.output.incomplete
            || value.output.refusal.is_some()
            || value.logprobs.is_some()
        {
            return Err(Self::Error::Unsupported("Gemini text candidate metadata"));
        }
        Self::from_text(value, &message.content)
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a ResponseChoice<TextDelta<S>, S>> for Candidate<'a> {
    type Error = crate::encoder::EncoderError;

    fn try_from(value: &'a ResponseChoice<TextDelta<S>, S>) -> Result<Self, Self::Error> {
        let delta = &value.output;
        if !matches!(delta.role, None | Some(Role::Assistant))
            || delta.content_index.is_some()
            || delta.citation.is_some()
            || delta.refusal.is_some()
            || delta.tool_calls.is_some()
            || delta.reasoning.is_some()
            || delta.reasoning_content.is_some()
            || delta.reasoning_details.is_some()
            || value.logprobs.is_some()
        {
            return Err(Self::Error::Unsupported("Gemini text delta metadata"));
        }
        Self::from_text(value, &delta.content)
    }
}

impl<'a> Candidate<'a> {
    fn from_text<S: AsRef<str>, T>(
        value: &'a ResponseChoice<T, S>,
        content: &'a Option<Content<S>>,
    ) -> Result<Self, crate::encoder::EncoderError> {
        let content = match content {
            Some(Content::Text(text)) => Some(ModelContent {
                role: ModelRole::Model,
                parts: [Part {
                    text: text.as_ref(),
                }],
            }),
            None => None,
            _ => {
                return Err(crate::encoder::EncoderError::Unsupported(
                    "Gemini candidate content",
                ));
            }
        };
        let finish_reason = value
            .native_finish_reason
            .as_ref()
            .map(AsRef::as_ref)
            .or_else(|| {
                value
                    .finish_reason
                    .as_ref()
                    .map(|reason| match reason.as_ref() {
                        "stop" => "STOP",
                        "length" => "MAX_TOKENS",
                        "content_filter" => "SAFETY",
                        _ => "OTHER",
                    })
            });
        Ok(Self {
            index: value.index,
            content,
            finish_reason,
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

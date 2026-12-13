use crate::llm::text::component::{PromptTokensDetails, ResponseError, ResponseUsage};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum ThinkingOutput<'a> {
    Thinking {
        thinking: &'a str,
        signature: &'a str,
    },
    RedactedThinking {
        data: &'a str,
    },
}

#[derive(Clone, Copy, Default, Deserialize)]
pub(super) struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
}

impl Usage {
    pub(super) fn update(&mut self, next: Self) {
        self.input_tokens = next.input_tokens.or(self.input_tokens);
        self.output_tokens = next.output_tokens.or(self.output_tokens);
        self.cache_creation_input_tokens = next
            .cache_creation_input_tokens
            .or(self.cache_creation_input_tokens);
        self.cache_read_input_tokens = next
            .cache_read_input_tokens
            .or(self.cache_read_input_tokens);
    }
}

impl TryFrom<Usage> for ResponseUsage<&str> {
    type Error = &'static str;

    fn try_from(usage: Usage) -> Result<Self, Self::Error> {
        let cached_tokens = usage.cache_read_input_tokens.unwrap_or(0);
        let cache_creation_tokens = usage.cache_creation_input_tokens.unwrap_or(0);
        let prompt_tokens = usage
            .input_tokens
            .ok_or("missing input tokens")?
            .checked_add(cache_creation_tokens)
            .and_then(|total| total.checked_add(cached_tokens))
            .ok_or("token total overflow")?;
        let completion_tokens = usage.output_tokens.ok_or("missing output tokens")?;
        Ok(Self {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens
                .checked_add(completion_tokens)
                .ok_or("token total overflow")?,
            cost: None,
            is_byok: None,
            prompt_tokens_details: (usage.cache_read_input_tokens.is_some()
                || usage.cache_creation_input_tokens.is_some())
            .then_some(PromptTokensDetails::Cache {
                cached_tokens,
                cache_creation_tokens,
            }),
            completion_tokens_details: None,
            timing: Default::default(),
            cost_details: None,
        })
    }
}

#[derive(Deserialize)]
pub(super) struct Error<'a> {
    #[serde(rename = "type")]
    pub kind: &'a str,
    pub message: &'a str,
}

impl<'a> From<Error<'a>> for ResponseError<&'a str> {
    fn from(error: Error<'a>) -> Self {
        Self {
            code: match error.kind {
                "invalid_request_error" => 400,
                "authentication_error" => 401,
                "billing_error" => 402,
                "permission_error" => 403,
                "not_found_error" => 404,
                "request_too_large" => 413,
                "rate_limit_error" => 429,
                "overloaded_error" => 529,
                _ => 500,
            },
            message: error.message,
            metadata: None,
        }
    }
}
#[derive(Clone, Copy, Serialize)]
pub(super) struct UsageOutput {
    input_tokens: u64,
    output_tokens: u64,
}

impl<S> From<&ResponseUsage<S>> for UsageOutput {
    fn from(usage: &ResponseUsage<S>) -> Self {
        Self {
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
        }
    }
}

#[derive(Serialize)]
pub(super) struct ErrorOutput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    message: &'a str,
}

impl<'a, S: AsRef<str>> From<&'a ResponseError<S>> for ErrorOutput<'a> {
    fn from(error: &'a ResponseError<S>) -> Self {
        Self {
            kind: match error.code {
                400 => "invalid_request_error",
                401 => "authentication_error",
                402 => "billing_error",
                403 => "permission_error",
                404 => "not_found_error",
                413 => "request_too_large",
                429 => "rate_limit_error",
                529 => "overloaded_error",
                _ => "api_error",
            },
            message: error.message.as_ref(),
        }
    }
}

pub(super) struct StopReason;

impl StopReason {
    pub(super) fn normalize(reason: &str) -> &str {
        match reason {
            "end_turn" | "stop_sequence" => "stop",
            "max_tokens" | "model_context_window_exceeded" => "length",
            "tool_use" => "tool_calls",
            "refusal" => "content_filter",
            other => other,
        }
    }

    pub(super) fn encode(native: Option<&str>, normalized: Option<&str>) -> Option<&'static str> {
        match (native, normalized) {
            (Some("end_turn"), _) => Some("end_turn"),
            (Some("max_tokens"), _) => Some("max_tokens"),
            (Some("refusal"), _) => Some("refusal"),
            (Some("pause_turn"), _) => Some("pause_turn"),
            (Some("tool_use"), _) => Some("tool_use"),
            (Some("model_context_window_exceeded"), _) => Some("model_context_window_exceeded"),
            (_, Some("stop")) => Some("end_turn"),
            (_, Some("length")) => Some("max_tokens"),
            (_, Some("content_filter")) => Some("refusal"),
            (_, Some("tool_calls")) => Some("tool_use"),
            _ => None,
        }
    }

    pub(super) fn is_hosted_tool_kind(kind: &str) -> bool {
        kind == "server_tool_use" || (kind != "tool_result" && kind.ends_with("_tool_result"))
    }
}

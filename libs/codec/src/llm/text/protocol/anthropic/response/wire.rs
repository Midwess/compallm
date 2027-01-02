use crate::llm::text::component::{
    CompletionTokensDetails, LongCacheWrites, PromptTokensDetails, ResponseError, ResponseUsage,
};
use crate::llm::text::response::Finish;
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
pub(in crate::llm::text) struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation: Option<CacheCreation>,
    output_tokens_details: Option<OutputTokensDetails>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct CacheCreation {
    #[serde(default)]
    ephemeral_5m_input_tokens: u64,
    #[serde(default)]
    ephemeral_1h_input_tokens: u64,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct OutputTokensDetails {
    thinking_tokens: u64,
}

impl Usage {
    pub(in crate::llm::text) fn update(&mut self, next: Self) {
        self.input_tokens = next.input_tokens.or(self.input_tokens);
        self.output_tokens = next.output_tokens.or(self.output_tokens);
        self.cache_creation_input_tokens = next
            .cache_creation_input_tokens
            .or(self.cache_creation_input_tokens);
        self.cache_read_input_tokens = next
            .cache_read_input_tokens
            .or(self.cache_read_input_tokens);
        self.cache_creation = next.cache_creation.or(self.cache_creation);
        self.output_tokens_details = next.output_tokens_details.or(self.output_tokens_details);
    }
}

impl TryFrom<Usage> for ResponseUsage<&str> {
    type Error = &'static str;

    fn try_from(usage: Usage) -> Result<Self, Self::Error> {
        let cached_tokens = usage.cache_read_input_tokens.unwrap_or(0);
        let cache_write_tokens = match (usage.cache_creation_input_tokens, usage.cache_creation) {
            (Some(tokens), _) => tokens,
            (None, Some(by_lifetime)) => by_lifetime
                .ephemeral_5m_input_tokens
                .checked_add(by_lifetime.ephemeral_1h_input_tokens)
                .ok_or("token total overflow")?,
            (None, None) => 0,
        };
        let prompt_tokens = usage
            .input_tokens
            .ok_or("missing input tokens")?
            .checked_add(cache_write_tokens)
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
            prompt_tokens_details: Some(PromptTokensDetails::Cache {
                cached_tokens,
                cache_write_tokens,
                long_writes: LongCacheWrites {
                    one_hour: usage
                        .cache_creation
                        .map_or(0, |by_lifetime| by_lifetime.ephemeral_1h_input_tokens),
                    twelve_hours: 0,
                },
            }),
            completion_tokens_details: usage.output_tokens_details.map(|details| {
                CompletionTokensDetails::Reasoning {
                    reasoning_tokens: details.thinking_tokens,
                }
            }),
            timing: None,
            cost_details: None,
        })
    }
}

#[derive(Clone, Copy, Deserialize)]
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
#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct UsageOutput {
    input_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_creation: Option<CacheCreation>,
    output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_tokens_details: Option<OutputTokensDetails>,
}

impl<S: AsRef<str>> From<&ResponseUsage<S>> for UsageOutput {
    fn from(usage: &ResponseUsage<S>) -> Self {
        let cache_read_input_tokens = usage.cached_tokens();
        let cache_creation_input_tokens = usage.cache_write_tokens();
        let one_hour = usage.long_cache_writes().one_hour;
        Self {
            // Anthropic counts cached input outside `input_tokens`.
            input_tokens: usage
                .prompt_tokens
                .saturating_sub(cache_read_input_tokens)
                .saturating_sub(cache_creation_input_tokens),
            cache_creation_input_tokens,
            cache_read_input_tokens,
            cache_creation: (one_hour != 0).then(|| CacheCreation {
                ephemeral_5m_input_tokens: cache_creation_input_tokens.saturating_sub(one_hour),
                ephemeral_1h_input_tokens: one_hour,
            }),
            output_tokens: usage.completion_tokens,
            output_tokens_details: usage
                .reasoning_tokens()
                .map(|thinking_tokens| OutputTokensDetails { thinking_tokens }),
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

    /// Keeps a native reason that says more than the shared one, such as `pause_turn`.
    pub(super) fn encode(finish: Finish, native: Option<&str>) -> &'static str {
        let named = match native {
            Some("end_turn") => "end_turn",
            Some("max_tokens") => "max_tokens",
            Some("refusal") => "refusal",
            Some("pause_turn") => "pause_turn",
            Some("tool_use") => "tool_use",
            Some("model_context_window_exceeded") => "model_context_window_exceeded",
            _ => "",
        };
        if !named.is_empty() && Finish::from(named) == finish {
            return named;
        }
        match finish {
            Finish::Stop => "end_turn",
            Finish::Length => "max_tokens",
            Finish::ToolCalls => "tool_use",
            Finish::ContentFilter => "refusal",
        }
    }

    /// Whether a block belongs to a tool or feature that Anthropic runs itself.
    ///
    /// Anthropic adds such blocks over time, so every unknown kind counts as one.
    pub(super) fn is_hosted_tool_kind(kind: &str) -> bool {
        !matches!(
            kind,
            "" | "text" | "tool_use" | "tool_result" | "thinking" | "redacted_thinking"
        )
    }
}

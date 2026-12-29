pub mod sse;
pub mod text;

pub use sse::{CitationDelta, SSETextResponseComponent, StreamChoices, TextDelta, ToolCallDelta};
pub use text::{GeminiGrounding, ResponseMessage, TextResponseComponent};

use crate::json::JsonView;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CitationFormat {
    Anthropic,
    OpenAIResponses,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseScope {
    Response,
    Choice(u32),
    OutputItem(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionStatus {
    Completed,
    Incomplete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IncompleteReason<S = String> {
    OutputLimit,
    ContentFilter,
    Other(S),
    Unspecified,
}

impl<S> IncompleteReason<S> {
    pub(super) fn map_text<T>(self, convert: impl FnOnce(S) -> T) -> IncompleteReason<T> {
        match self {
            Self::OutputLimit => IncompleteReason::OutputLimit,
            Self::ContentFilter => IncompleteReason::ContentFilter,
            Self::Other(value) => IncompleteReason::Other(convert(value)),
            Self::Unspecified => IncompleteReason::Unspecified,
        }
    }
}

impl IncompleteReason {
    pub(crate) fn from_finish_reason(reason: &str) -> Option<Self> {
        match reason {
            "length"
            | "max_tokens"
            | "max_output_tokens"
            | "MAX_TOKENS"
            | "model_context_window_exceeded" => Some(Self::OutputLimit),
            "content_filter" | "SAFETY" => Some(Self::ContentFilter),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseMetadata<S = String> {
    pub id: S,
    pub created: Option<u64>,
    pub model: S,
    pub provider: Option<S>,
    pub system_fingerprint: Option<S>,
    pub service_tier: Option<S>,
    pub incomplete: Option<IncompleteReason<S>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseChoice<T, S = String> {
    pub index: u32,
    pub output: T,
    pub finish_reason: Option<S>,
    pub native_finish_reason: Option<S>,
    pub logprobs: Option<JsonView<S>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResponseUsage<S = String> {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cost: Option<f64>,
    pub is_byok: Option<bool>,
    pub prompt_tokens_details: Option<PromptTokensDetails<S>>,
    pub completion_tokens_details: Option<JsonView<S>>,
    pub timing: ResponseTiming,
    pub cost_details: Option<JsonView<S>>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
pub enum PromptTokensDetails<S = String> {
    Reported(JsonView<S>),
    Cache {
        cached_tokens: u64,
        cache_creation_tokens: u64,
    },
}

impl<S> PromptTokensDetails<S> {
    fn map_text<T>(self, convert: impl FnMut(S) -> T) -> PromptTokensDetails<T> {
        match self {
            Self::Reported(view) => PromptTokensDetails::Reported(view.map_text(convert)),
            Self::Cache {
                cached_tokens,
                cache_creation_tokens,
            } => PromptTokensDetails::Cache {
                cached_tokens,
                cache_creation_tokens,
            },
        }
    }
}

/// Durations measured by the provider, in nanoseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct ResponseTiming {
    pub total_duration: Option<u64>,
    pub load_duration: Option<u64>,
    pub prompt_eval_duration: Option<u64>,
    pub eval_duration: Option<u64>,
}

impl ResponseTiming {
    pub(crate) fn is_empty(self) -> bool {
        self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseError<S = String> {
    pub code: u32,
    pub message: S,
    pub metadata: Option<JsonView<S>>,
}

impl<S> ResponseMetadata<S> {
    pub(in crate::llm::text) fn map_text<T>(
        self,
        mut convert: impl FnMut(S) -> T,
    ) -> ResponseMetadata<T> {
        ResponseMetadata {
            id: convert(self.id),
            created: self.created,
            model: convert(self.model),
            provider: self.provider.map(&mut convert),
            system_fingerprint: self.system_fingerprint.map(&mut convert),
            service_tier: self.service_tier.map(&mut convert),
            incomplete: self.incomplete.map(|reason| reason.map_text(convert)),
        }
    }
}

impl<O, S> ResponseChoice<O, S> {
    pub(in crate::llm::text) fn map_output<T, R, F: FnMut(S) -> R>(
        self,
        map: impl FnOnce(O, &mut F) -> T,
        convert: &mut F,
    ) -> ResponseChoice<T, R> {
        ResponseChoice {
            index: self.index,
            output: map(self.output, convert),
            finish_reason: self.finish_reason.map(&mut *convert),
            native_finish_reason: self.native_finish_reason.map(&mut *convert),
            logprobs: self.logprobs.map(|value| value.map_text(convert)),
        }
    }
}

impl<S> ResponseUsage<S> {
    pub(in crate::llm::text) fn map_text<T>(
        self,
        mut convert: impl FnMut(S) -> T,
    ) -> ResponseUsage<T> {
        ResponseUsage {
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            total_tokens: self.total_tokens,
            cost: self.cost,
            is_byok: self.is_byok,
            prompt_tokens_details: self
                .prompt_tokens_details
                .map(|value| value.map_text(&mut convert)),
            completion_tokens_details: self
                .completion_tokens_details
                .map(|value| value.map_text(&mut convert)),
            timing: self.timing,
            cost_details: self.cost_details.map(|value| value.map_text(convert)),
        }
    }
}

impl<S: Into<String>> ResponseUsage<S> {
    pub fn into_owned(self) -> ResponseUsage {
        self.map_text(Into::into)
    }
}

impl<S: AsRef<str>> ResponseUsage<S> {
    pub(in crate::llm::text) fn borrowed(&self) -> ResponseUsage<&str> {
        ResponseUsage {
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            total_tokens: self.total_tokens,
            cost: self.cost,
            is_byok: self.is_byok,
            prompt_tokens_details: self.prompt_tokens_details.as_ref().map(
                |details| match details {
                    PromptTokensDetails::Reported(view) => {
                        PromptTokensDetails::Reported(view.borrowed())
                    }
                    PromptTokensDetails::Cache {
                        cached_tokens,
                        cache_creation_tokens,
                    } => PromptTokensDetails::Cache {
                        cached_tokens: *cached_tokens,
                        cache_creation_tokens: *cache_creation_tokens,
                    },
                },
            ),
            completion_tokens_details: self
                .completion_tokens_details
                .as_ref()
                .map(JsonView::borrowed),
            timing: self.timing,
            cost_details: self.cost_details.as_ref().map(JsonView::borrowed),
        }
    }
}

impl<S> ResponseError<S> {
    pub(in crate::llm::text) fn map_text<T>(
        self,
        mut convert: impl FnMut(S) -> T,
    ) -> ResponseError<T> {
        ResponseError {
            code: self.code,
            message: convert(self.message),
            metadata: self.metadata.map(|value| value.map_text(convert)),
        }
    }
}

impl ResponseMetadata<()> {
    pub(in crate::llm::text) fn response_timestamp() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs())
    }
}

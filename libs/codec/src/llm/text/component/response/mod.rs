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

impl<S: AsRef<str>> IncompleteReason<S> {
    pub(in crate::llm::text) fn to_owned_reason(&self) -> IncompleteReason {
        match self {
            Self::OutputLimit => IncompleteReason::OutputLimit,
            Self::ContentFilter => IncompleteReason::ContentFilter,
            Self::Other(value) => IncompleteReason::Other(value.as_ref().to_owned()),
            Self::Unspecified => IncompleteReason::Unspecified,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    pub completion_tokens_details: Option<CompletionTokensDetails<S>>,
    /// Reported only by Ollama, in its last record.
    pub timing: Option<Box<ResponseTiming>>,
    pub cost_details: Option<JsonView<S>>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
pub enum PromptTokensDetails<S = String> {
    Reported(JsonView<S>),
    Cache {
        cached_tokens: u64,
        cache_write_tokens: u64,
        #[serde(skip)]
        long_writes: LongCacheWrites,
    },
}

/// Cache writes kept longer than the provider default, which can cost more.
///
/// They are part of the cache-write count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LongCacheWrites {
    pub one_hour: u64,
    pub twelve_hours: u64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
pub enum CompletionTokensDetails<S = String> {
    Reported(JsonView<S>),
    Reasoning { reasoning_tokens: u64 },
}

impl<S> CompletionTokensDetails<S> {
    fn map_text<T>(self, convert: impl FnMut(S) -> T) -> CompletionTokensDetails<T> {
        match self {
            Self::Reported(view) => CompletionTokensDetails::Reported(view.map_text(convert)),
            Self::Reasoning { reasoning_tokens } => {
                CompletionTokensDetails::Reasoning { reasoning_tokens }
            }
        }
    }
}

impl<S> PromptTokensDetails<S> {
    fn map_text<T>(self, convert: impl FnMut(S) -> T) -> PromptTokensDetails<T> {
        match self {
            Self::Reported(view) => PromptTokensDetails::Reported(view.map_text(convert)),
            Self::Cache {
                cached_tokens,
                cache_write_tokens,
                long_writes,
            } => PromptTokensDetails::Cache {
                cached_tokens,
                cache_write_tokens,
                long_writes,
            },
        }
    }
}

/// Durations measured by the provider, in nanoseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
    /// Prompt tokens read from the provider cache, or zero if none are reported.
    pub fn cached_tokens(&self) -> u64 {
        match &self.prompt_tokens_details {
            Some(PromptTokensDetails::Reported(details)) => details.count("cached_tokens"),
            Some(PromptTokensDetails::Cache { cached_tokens, .. }) => Some(*cached_tokens),
            None => None,
        }
        .unwrap_or(0)
    }

    /// Prompt tokens written to the provider cache, or zero if none are reported.
    pub fn cache_write_tokens(&self) -> u64 {
        match &self.prompt_tokens_details {
            Some(PromptTokensDetails::Reported(details)) => details.count("cache_write_tokens"),
            Some(PromptTokensDetails::Cache {
                cache_write_tokens, ..
            }) => Some(*cache_write_tokens),
            None => None,
        }
        .unwrap_or(0)
    }

    /// Cache writes the provider reports with a longer lifetime.
    pub fn long_cache_writes(&self) -> LongCacheWrites {
        match &self.prompt_tokens_details {
            Some(PromptTokensDetails::Reported(details)) => LongCacheWrites {
                one_hour: 0,
                twelve_hours: details
                    .borrowed()
                    .member("cache_write_tokens_details")
                    .and_then(|lifetimes| lifetimes.count("ttl_12h_tokens"))
                    .unwrap_or(0),
            },
            Some(PromptTokensDetails::Cache { long_writes, .. }) => *long_writes,
            None => LongCacheWrites::default(),
        }
    }

    /// Completion tokens spent on reasoning, if the provider reports them.
    pub fn reasoning_tokens(&self) -> Option<u64> {
        match self.completion_tokens_details.as_ref()? {
            CompletionTokensDetails::Reported(details) => details.count("reasoning_tokens"),
            CompletionTokensDetails::Reasoning { reasoning_tokens } => Some(*reasoning_tokens),
        }
    }

    /// Completes the counts from the reported total.
    ///
    /// A missing total is the sum of both counts. A larger total means the provider
    /// left reasoning out of the completion count, so the difference is output.
    pub(in crate::llm::text) fn with_reported_total(mut self, total: Option<u64>) -> Self {
        let counted = self.prompt_tokens.saturating_add(self.completion_tokens);
        self.total_tokens = total.unwrap_or(counted);
        self.completion_tokens = self
            .completion_tokens
            .saturating_add(self.total_tokens.saturating_sub(counted));
        self
    }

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
                        cache_write_tokens,
                        long_writes,
                    } => PromptTokensDetails::Cache {
                        cached_tokens: *cached_tokens,
                        cache_write_tokens: *cache_write_tokens,
                        long_writes: *long_writes,
                    },
                },
            ),
            completion_tokens_details: self.completion_tokens_details.as_ref().map(|details| {
                match details {
                    CompletionTokensDetails::Reported(view) => {
                        CompletionTokensDetails::Reported(view.borrowed())
                    }
                    CompletionTokensDetails::Reasoning { reasoning_tokens } => {
                        CompletionTokensDetails::Reasoning {
                            reasoning_tokens: *reasoning_tokens,
                        }
                    }
                }
            }),
            timing: self.timing.clone(),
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

impl<S: AsRef<str>> ResponseError<S> {
    pub(in crate::llm::text) fn borrowed(&self) -> ResponseError<&str> {
        ResponseError {
            code: self.code,
            message: self.message.as_ref(),
            metadata: self.metadata.as_ref().map(JsonView::borrowed),
        }
    }
}

impl ResponseUsage {
    /// Keeps the token details of an earlier report when this one has none.
    pub(in crate::llm::text) fn keep_details(&mut self, earlier: Self) {
        self.prompt_tokens_details = self
            .prompt_tokens_details
            .take()
            .or(earlier.prompt_tokens_details);
        self.completion_tokens_details = self
            .completion_tokens_details
            .take()
            .or(earlier.completion_tokens_details);
    }
}

impl ResponseMetadata<()> {
    pub(in crate::llm::text) fn response_timestamp() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs())
    }
}

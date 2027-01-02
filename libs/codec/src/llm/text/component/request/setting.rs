use crate::json::JsonView;

/// A request setting that only some protocols accept. Encoders skip the settings their
/// protocol has no field for.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting<S = String> {
    Temperature(f64),
    Seed(i64),
    PresencePenalty(f64),
    FrequencyPenalty(f64),
    /// Requests token log probabilities and the number of alternatives per token.
    LogProbs {
        top: Option<u32>,
    },
    /// Identifies the end user to the provider.
    User(S),
    ServiceTier(S),
    /// Selects how long answers should be.
    Verbosity(S),
    /// Caller-defined string values stored with the request.
    Metadata(JsonView<S>),
    SafetyIdentifier(S),
    PromptCacheKey(S),
    /// Lets the provider search the web.
    WebSearch(WebSearch<S>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSearch<S = String> {
    /// How much search context to use: `low`, `medium`, or `high`.
    pub context_size: Option<S>,
    /// An object holding an approximate city, region, country, and timezone.
    pub location: Option<JsonView<S>>,
}

impl<S> Setting<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> Setting<T> {
        match self {
            Self::Temperature(value) => Setting::Temperature(value),
            Self::Seed(value) => Setting::Seed(value),
            Self::PresencePenalty(value) => Setting::PresencePenalty(value),
            Self::FrequencyPenalty(value) => Setting::FrequencyPenalty(value),
            Self::LogProbs { top } => Setting::LogProbs { top },
            Self::User(value) => Setting::User(convert(value)),
            Self::ServiceTier(value) => Setting::ServiceTier(convert(value)),
            Self::Verbosity(value) => Setting::Verbosity(convert(value)),
            Self::Metadata(value) => Setting::Metadata(value.map_text(convert)),
            Self::SafetyIdentifier(value) => Setting::SafetyIdentifier(convert(value)),
            Self::PromptCacheKey(value) => Setting::PromptCacheKey(convert(value)),
            Self::WebSearch(value) => Setting::WebSearch(WebSearch {
                context_size: value.context_size.map(&mut convert),
                location: value.location.map(|view| view.map_text(convert)),
            }),
        }
    }
}

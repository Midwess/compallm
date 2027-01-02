use super::ProviderUsageStatus;
use codec::llm::text::component::ResponseTiming;
use compallm_core::catalog::{Currency, Meter, Price, Rate, TokenPrice, Unit};

/// Tokens that one provider attempt used, with the provider rates that applied.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ProviderTokenUsage {
    #[prost(sfixed64, tag = "1")]
    pub id: i64,
    #[prost(sfixed64, tag = "2")]
    pub organization_id: i64,
    #[prost(sfixed64, tag = "3")]
    pub facing_model_usage_id: i64,
    #[prost(sfixed64, tag = "4")]
    pub attempt_id: i64,
    #[prost(sfixed64, tag = "5")]
    pub router_route_id: i64,
    #[prost(sfixed64, tag = "6")]
    pub integrated_model_id: i64,
    #[prost(sfixed64, tag = "7")]
    pub integrated_provider_id: i64,
    #[prost(string, optional, tag = "8")]
    pub provider_request_id: Option<String>,
    #[prost(enumeration = "ProviderUsageStatus", tag = "9")]
    pub status: i32,
    #[prost(string, optional, tag = "10")]
    pub input_usd_per_million_tokens: Option<String>,
    #[prost(string, optional, tag = "11")]
    pub output_usd_per_million_tokens: Option<String>,
    #[prost(string, optional, tag = "12")]
    pub cached_usd_per_million_tokens: Option<String>,
    #[prost(string, optional, tag = "13")]
    pub cache_creation_usd_per_million_tokens: Option<String>,
    /// Includes cached input.
    #[prost(uint64, optional, tag = "14")]
    pub input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "15")]
    pub cached_input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "16")]
    pub cache_creation_input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "17")]
    pub output_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "18")]
    pub reasoning_output_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "19")]
    pub total_tokens: Option<u64>,
    #[prost(sfixed64, tag = "20")]
    pub user_id: i64,
    #[prost(sfixed64, tag = "21")]
    pub api_key_id: i64,
    #[prost(sfixed64, tag = "22")]
    pub facing_model_id: i64,
    #[prost(string, tag = "23")]
    pub upstream_model: String,
    #[prost(int64, tag = "24")]
    pub recorded_at_ms: i64,
    /// JSON objects exactly as the provider reported them.
    #[prost(string, optional, tag = "25")]
    pub prompt_tokens_details_json: Option<String>,
    #[prost(string, optional, tag = "26")]
    pub completion_tokens_details_json: Option<String>,
    #[prost(message, optional, tag = "27")]
    pub timing: Option<UsageTiming>,
    /// What failed. Absent if the attempt succeeded.
    #[prost(string, optional, tag = "28")]
    pub error: Option<String>,
    /// Part of `cache_creation_input_tokens`, like the 12-hour count.
    #[prost(uint64, optional, tag = "29")]
    pub cache_creation_1h_input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "30")]
    pub cache_creation_12h_input_tokens: Option<u64>,
    #[prost(string, optional, tag = "31")]
    pub cache_creation_1h_usd_per_million_tokens: Option<String>,
    #[prost(string, optional, tag = "32")]
    pub cache_creation_12h_usd_per_million_tokens: Option<String>,
}

impl ProviderTokenUsage {
    pub const KIND: u8 = b't';
}

/// Durations in nanoseconds, measured by the provider.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct UsageTiming {
    #[prost(uint64, optional, tag = "1")]
    pub total_duration: Option<u64>,
    #[prost(uint64, optional, tag = "2")]
    pub load_duration: Option<u64>,
    #[prost(uint64, optional, tag = "3")]
    pub prompt_eval_duration: Option<u64>,
    #[prost(uint64, optional, tag = "4")]
    pub eval_duration: Option<u64>,
}

impl From<ResponseTiming> for UsageTiming {
    fn from(timing: ResponseTiming) -> Self {
        Self {
            total_duration: timing.total_duration,
            load_duration: timing.load_duration,
            prompt_eval_duration: timing.prompt_eval_duration,
            eval_duration: timing.eval_duration,
        }
    }
}

/// USD rates per million tokens. A rate is absent if it is unknown or uses another currency.
#[derive(Default)]
pub(in crate::router) struct TokenRates {
    pub(in crate::router) input: Option<String>,
    pub(in crate::router) output: Option<String>,
    pub(in crate::router) cached: Option<String>,
    pub(in crate::router) cache_creation: Option<String>,
    pub(in crate::router) cache_creation_1h: Option<String>,
    pub(in crate::router) cache_creation_12h: Option<String>,
}

impl From<&TokenPrice> for TokenRates {
    fn from(price: &TokenPrice) -> Self {
        let Price::Rates(rates) = &price.base else {
            return Self::default();
        };
        let meter = |meter| rates.get(&meter).and_then(usd_per_million);
        Self {
            input: meter(Meter::InputTokens).or_else(|| meter(Meter::UncachedInputTokens)),
            output: meter(Meter::OutputTokens),
            cached: meter(Meter::CacheReadTokens),
            cache_creation: meter(Meter::CacheWriteTokens),
            cache_creation_1h: price.cache_write_1h.as_ref().and_then(usd_per_million),
            cache_creation_12h: price.cache_write_12h.as_ref().and_then(usd_per_million),
        }
    }
}

fn usd_per_million(rate: &Rate) -> Option<String> {
    let Rate::Metered(rate) = rate else {
        return None;
    };
    if rate.currency != Currency::Usd || rate.per.unit != Unit::Token {
        return None;
    }
    let amount = rate
        .amount
        .value()
        .checked_mul(1_000_000_u32.into())?
        .checked_div(rate.per.quantity.value())?;
    Some(amount.normalize().to_string())
}

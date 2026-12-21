use crate::llm::text::component::{AnthropicCacheControl, AnthropicCacheTtl};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct CacheControl {
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl: Option<Ttl>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Ephemeral,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Ttl {
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl From<CacheControl> for AnthropicCacheControl {
    fn from(value: CacheControl) -> Self {
        match value.kind {
            Kind::Ephemeral => Self::Ephemeral {
                ttl: value.ttl.map(|ttl| match ttl {
                    Ttl::FiveMinutes => AnthropicCacheTtl::FiveMinutes,
                    Ttl::OneHour => AnthropicCacheTtl::OneHour,
                }),
            },
        }
    }
}

impl From<AnthropicCacheControl> for CacheControl {
    fn from(value: AnthropicCacheControl) -> Self {
        match value {
            AnthropicCacheControl::Ephemeral { ttl } => Self {
                kind: Kind::Ephemeral,
                ttl: ttl.map(|ttl| match ttl {
                    AnthropicCacheTtl::FiveMinutes => Ttl::FiveMinutes,
                    AnthropicCacheTtl::OneHour => Ttl::OneHour,
                }),
            },
        }
    }
}

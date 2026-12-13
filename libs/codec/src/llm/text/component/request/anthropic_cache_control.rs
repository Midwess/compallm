#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnthropicCacheControl {
    Ephemeral { ttl: Option<AnthropicCacheTtl> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnthropicCacheTtl {
    FiveMinutes,
    OneHour,
}

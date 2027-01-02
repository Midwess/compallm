use super::ProviderUsageStatus;

/// Audio that one provider attempt used in one direction. The router does not write this record yet.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ProviderAudioUsage {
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
    pub usd_per_second: Option<String>,
    #[prost(string, optional, tag = "11")]
    pub usd_per_million_characters: Option<String>,
    #[prost(enumeration = "UsageDirection", tag = "12")]
    pub direction: i32,
    #[prost(string, optional, tag = "13")]
    pub duration_seconds: Option<String>,
    #[prost(uint64, optional, tag = "14")]
    pub character_count: Option<u64>,
}

impl ProviderAudioUsage {
    pub const KIND: u8 = b'a';
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum UsageDirection {
    Unspecified = 0,
    Input = 1,
    Output = 2,
}

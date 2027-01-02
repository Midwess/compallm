use super::{PriceSnapshot, ProviderUsageStatus};

/// One client request, with the organization-facing rates that applied.
#[derive(Clone, PartialEq, prost::Message)]
pub struct FacingModelUsage {
    #[prost(sfixed64, tag = "1")]
    pub id: i64,
    #[prost(sfixed64, tag = "2")]
    pub organization_id: i64,
    #[prost(sfixed64, optional, tag = "3")]
    pub user_id: Option<i64>,
    #[prost(sfixed64, optional, tag = "4")]
    pub api_key_id: Option<i64>,
    #[prost(sfixed64, optional, tag = "5")]
    pub facing_model_revision_id: Option<i64>,
    /// Stays the same across revisions of the model.
    #[prost(sfixed64, tag = "6")]
    pub facing_model_id: i64,
    #[prost(int64, tag = "7")]
    pub recorded_at_ms: i64,
    #[prost(uint64, optional, tag = "8")]
    pub input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "9")]
    pub cached_input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "10")]
    pub cache_creation_input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "11")]
    pub output_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "12")]
    pub reasoning_output_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "13")]
    pub total_tokens: Option<u64>,
    #[prost(sfixed64, optional, tag = "14")]
    pub price_book_id: Option<i64>,
    #[prost(message, optional, tag = "15")]
    pub price: Option<PriceSnapshot>,
    /// The status of the last attempt.
    #[prost(enumeration = "ProviderUsageStatus", tag = "18")]
    pub status: i32,
    /// Part of `cache_creation_input_tokens`, like the 12-hour count.
    #[prost(uint64, optional, tag = "19")]
    pub cache_creation_1h_input_tokens: Option<u64>,
    #[prost(uint64, optional, tag = "20")]
    pub cache_creation_12h_input_tokens: Option<u64>,
}

impl FacingModelUsage {
    pub const KIND: u8 = b'f';
}

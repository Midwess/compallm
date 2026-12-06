use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Capability, ExactDecimal, Price, Reference, yaml::present};

catalog_enum!(SelectionStrategy {
    Ordered => "ordered",
    Weighted => "weighted",
    LeastBusy => "least_busy",
    Latency => "latency",
    Cost => "cost",
    Usage => "usage"
});

catalog_enum!(RetryError {
    RateLimited => "rate_limited",
    ServiceUnavailable => "service_unavailable",
    ConnectionFailed => "connection_failed"
});

catalog_enum!(RetryAfterResponseStarted {
    Never => "never"
});

catalog_enum!(UnknownCostPolicy {
    AllowAndRecord => "allow_and_record",
    Reject => "reject"
});

catalog_enum!(EstimatedCostPolicy {
    AllowAndLabel => "allow_and_label",
    Reject => "reject"
});

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProxyPatch {
    #[serde(
        rename = "match",
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub route_match: Option<RouteMatch>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub targets: Option<BTreeMap<String, Target>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub selection: Option<Selection>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cost_policy: Option<CostPolicy>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub price: Option<Price>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub retry: Option<Retry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteMatch {
    pub model: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub model: Reference,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub order: Option<u32>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub weight: Option<ExactDecimal>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub strategy: Option<SelectionStrategy>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub filter: Option<SelectionFilter>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectionFilter {
    pub require_capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostPolicy {
    pub unknown: UnknownCostPolicy,
    pub estimated: EstimatedCostPolicy,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Retry {
    pub errors: Vec<RetryError>,
    pub max_attempts: std::num::NonZeroU32,
    pub per_target: u32,
    pub timeout_ms: std::num::NonZeroU32,
    pub after_response_started: RetryAfterResponseStarted,
}

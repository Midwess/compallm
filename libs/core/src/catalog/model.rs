use std::collections::BTreeMap;

use anyhow::{Result, ensure};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Capability, CreditUnit, Currency, ExactDecimal, Operation, Price, Reference, RequestParameters,
    yaml::present,
};
use crate::provider::Headers;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelPatch {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub provider: Option<Reference>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub operations: Option<Vec<Operation>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub capabilities: Option<BTreeMap<Capability, BTreeMap<String, Value>>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub request: Option<RequestPatch>,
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
    pub limits: Option<LimitsPatch>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub schedule: Option<BTreeMap<String, Schedule>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reported_cost: Option<ReportedCost>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub credit_conversion: Option<CreditConversion>,
}

pub(super) fn validate_capability(
    capability: Capability,
    configuration: &BTreeMap<String, Value>,
) -> Result<()> {
    use Capability::*;

    for (field, value) in configuration {
        let (applies, min, max) = match field.as_str() {
            "minBudgetTokens" => (capability == Reasoning, 0, u32::MAX.into()),
            "maxThinkingTokenBudget" => (capability == Reasoning, 1, u32::MAX.into()),
            "maxImages" => (
                matches!(capability, Vision | ImageGeneration),
                1,
                i32::MAX as u64,
            ),
            "maxFiles" | "maxPages" => (capability == Pdf, 1, i32::MAX as u64),
            "maxBytesPerItem" => (
                matches!(capability, Vision | Pdf | Audio | AudioGeneration | Video),
                1,
                i64::MAX as u64,
            ),
            "maxDurationMs" => (
                matches!(capability, Audio | AudioGeneration | Video),
                1,
                i64::MAX as u64,
            ),
            "maxTools" | "maxNameLength" => (capability == ToolCall, 1, i32::MAX as u64),
            "maxResults" => (capability == Search, 1, i32::MAX as u64),
            "defaultDimensions" => (capability == Embedding, 1, i32::MAX as u64),
            "minPrefixTokens" => (capability == PromptCaching, 0, i64::MAX as u64),
            "maxBreakpoints" => (capability == PromptCaching, 1, i32::MAX as u64),
            _ => continue,
        };
        ensure!(
            applies
                && value
                    .as_u64()
                    .is_some_and(|value| (min..=max).contains(&value)),
            "invalid {capability:?} capability field {field}"
        );
    }

    if let Some(dimensions) = configuration.get("dimensions") {
        ensure!(capability == Embedding, "dimensions require embedding");
        let dimensions = dimensions
            .as_array()
            .filter(|dimensions| !dimensions.is_empty())
            .ok_or_else(|| anyhow::anyhow!("expected a nonempty dimensions array"))?;
        ensure!(
            dimensions.iter().all(|value| value
                .as_u64()
                .is_some_and(|value| (1..=i32::MAX as u64).contains(&value))),
            "invalid embedding dimensions"
        );
        ensure!(
            configuration
                .get("defaultDimensions")
                .is_none_or(|default| dimensions.contains(default)),
            "defaultDimensions must be in dimensions"
        );
    }

    let minimum = configuration.get("minBudgetTokens").and_then(Value::as_u64);
    let maximum = configuration
        .get("maxThinkingTokenBudget")
        .and_then(Value::as_u64);
    ensure!(
        minimum.zip(maximum).is_none_or(|(min, max)| min <= max),
        "minimum thinking budget exceeds maximum"
    );
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestPatch {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parameters: Option<RequestParameters>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub headers: Option<Headers>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub body: Option<crate::provider::BodyDefaults>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LimitsPatch {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub context: Option<Limit>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub input: Option<Limit>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub output: Option<Limit>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub output_min: Option<Limit>,
}

impl LimitsPatch {
    pub(super) fn validate(&self) -> Result<()> {
        let context = self.context.and_then(Limit::numeric);
        let input = self.input.and_then(Limit::numeric);
        let output = self.output.and_then(Limit::numeric);
        let minimum = self.output_min.and_then(Limit::numeric);
        ensure!(
            context.is_none_or(|context| {
                input
                    .into_iter()
                    .chain(output)
                    .all(|limit| limit <= context)
            }),
            "token limit exceeds context"
        );
        ensure!(
            minimum
                .zip(output)
                .is_none_or(|(minimum, output)| minimum <= output),
            "inconsistent output limits"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Limit {
    Known(std::num::NonZeroU32),
    Unspecified(LimitKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    Unknown,
    Disabled,
}

impl Limit {
    pub const fn numeric(self) -> Option<u32> {
        match self {
            Self::Known(value) => Some(value.get()),
            Self::Unspecified(_) => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Schedule {
    pub timezone: String,
    pub weekdays: Vec<u8>,
    pub start: String,
    pub end: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cross_midnight: Option<CrossMidnight>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossMidnight {
    StartDay,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedCost {
    pub adapter: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreditConversion {
    pub unit: CreditUnit,
    pub amount_per_credit: ExactDecimal,
    pub currency: Currency,
    pub source: String,
}

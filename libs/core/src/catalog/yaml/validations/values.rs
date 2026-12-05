use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde_json::Value;

use crate::catalog::{
    Capability, Limit, LimitsPatch, ParameterType, Price, Rate, RequestParameter,
};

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

pub(super) fn validate_limits(limits: &LimitsPatch) -> Result<()> {
    let context = limits.context.and_then(Limit::numeric);
    let input = limits.input.and_then(Limit::numeric);
    let output = limits.output.and_then(Limit::numeric);
    let minimum = limits.output_min.and_then(Limit::numeric);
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

pub(super) fn validate_parameters(parameters: &BTreeMap<String, RequestParameter>) -> Result<()> {
    for (name, parameter) in parameters {
        ensure!(!name.trim().is_empty(), "empty request parameter name");
        let min = parameter.min;
        let max = parameter.max;
        let step = parameter.step;
        ensure!(
            parameter.kind == ParameterType::Number
                || (min.is_none() && max.is_none() && step.is_none()),
            "numeric bounds on nonnumeric parameter {name}"
        );
        ensure!(
            [min, max, step].into_iter().flatten().all(f64::is_finite)
                && min.zip(max).is_none_or(|(min, max)| min <= max)
                && step.is_none_or(|step| step > 0.0),
            "invalid numeric bounds on parameter {name}"
        );
        if let Some(items) = &parameter.items {
            ensure!(
                parameter.kind == ParameterType::Array
                    && items.min.zip(items.max).is_none_or(|(min, max)| min <= max),
                "invalid item bounds on parameter {name}"
            );
        }
        if !parameter.choices.is_empty() {
            ensure!(
                parameter.kind == ParameterType::Select,
                "choices on nonselect parameter {name}"
            );
            let mut values = BTreeSet::new();
            for choice in &parameter.choices {
                ensure!(values.insert(&choice.value), "duplicate choice on {name}");
                validate_parameters(&choice.fields)?;
            }
        }
    }
    Ok(())
}

pub(super) fn validate_price(price: &Price) -> Result<()> {
    let Price::Rates(rates) = price else {
        return Ok(());
    };
    for (&meter, rate) in rates {
        if let Rate::Metered(rate) = rate {
            ensure!(
                !rate.per.quantity.value().is_zero(),
                "rate per {} must be positive",
                meter.as_str()
            );
            ensure!(
                meter.unit() == rate.per.unit,
                "incompatible unit for {}",
                meter.as_str()
            );
        }
    }
    Ok(())
}

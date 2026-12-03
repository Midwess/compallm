use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Operation;

pub type RequestParameters = BTreeMap<Operation, BTreeMap<String, RequestParameter>>;

catalog_enum!(ParameterType {
    Unknown => "unknown",
    Number => "number",
    Boolean => "boolean",
    Text => "text",
    Array => "array",
    Select => "select",
    Json => "json"
});

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestParameter {
    #[serde(rename = "type")]
    pub kind: ParameterType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiple: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<ParameterItems>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<ParameterChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_when: Option<ParameterCondition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParameterItems {
    #[serde(rename = "type")]
    pub kind: ParameterType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterChoice {
    pub value: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, RequestParameter>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParameterCondition {
    pub parameter: String,
    pub equals: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_value: Option<Value>,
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

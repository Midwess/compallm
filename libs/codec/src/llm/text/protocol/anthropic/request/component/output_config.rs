use crate::json::JsonView;
use crate::llm::text::component::{JsonSchema, ReasoningEffort, ResponseFormat};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::llm::text::protocol::anthropic::request) enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl From<Effort> for ReasoningEffort {
    fn from(value: Effort) -> Self {
        match value {
            Effort::Low => Self::Low,
            Effort::Medium => Self::Medium,
            Effort::High => Self::High,
            Effort::Xhigh => Self::XHigh,
            Effort::Max => Self::Max,
        }
    }
}

impl TryFrom<ReasoningEffort> for Effort {
    type Error = ();

    fn try_from(value: ReasoningEffort) -> Result<Self, Self::Error> {
        Ok(match value {
            ReasoningEffort::Low => Self::Low,
            ReasoningEffort::Medium => Self::Medium,
            ReasoningEffort::High => Self::High,
            ReasoningEffort::XHigh => Self::Xhigh,
            ReasoningEffort::Max => Self::Max,
            ReasoningEffort::None | ReasoningEffort::Minimal => return Err(()),
        })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct OutputConfig<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    pub format: Option<Format<'a>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct Format<'a> {
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(borrow)]
    schema: JsonView<&'a str>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    JsonSchema,
}

impl<'a> From<Format<'a>> for ResponseFormat<&'a str> {
    fn from(value: Format<'a>) -> Self {
        Self::JsonSchema(JsonSchema {
            name: "response",
            description: None,
            strict: Some(true),
            schema: value.schema,
        })
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a ResponseFormat<S>> for Format<'a> {
    type Error = ();

    fn try_from(value: &'a ResponseFormat<S>) -> Result<Self, Self::Error> {
        let ResponseFormat::JsonSchema(value) = value else {
            return Err(());
        };
        let schema = value.schema.borrowed();
        if value.strict == Some(false) || schema.members().is_none() {
            return Err(());
        }
        Ok(Self {
            kind: Kind::JsonSchema,
            schema,
        })
    }
}

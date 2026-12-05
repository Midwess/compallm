use crate::llm::text::component::ToolChoice;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Auto,
    None,
    Any,
    Tool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct Choice<'a> {
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(
        borrow,
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compallm_serde_rules::borrowed::optional_text"
    )]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_parallel_tool_use: Option<bool>,
}

impl<'a> TryFrom<Choice<'a>> for ToolChoice<&'a str> {
    type Error = &'static str;

    fn try_from(value: Choice<'a>) -> Result<Self, Self::Error> {
        Ok(match (value.kind, value.name) {
            (Kind::Auto, None) => Self::Auto,
            (Kind::None, None) if value.disable_parallel_tool_use.is_none() => Self::None,
            (Kind::Any, None) => Self::Required,
            (Kind::Tool, Some(name)) if !name.is_empty() => Self::Function(name),
            _ => return Err("invalid Anthropic tool choice"),
        })
    }
}

impl<'a, S: AsRef<str>> From<&'a ToolChoice<S>> for Choice<'a> {
    fn from(value: &'a ToolChoice<S>) -> Self {
        let (kind, name) = match value {
            ToolChoice::Auto => (Kind::Auto, None),
            ToolChoice::None => (Kind::None, None),
            ToolChoice::Required => (Kind::Any, None),
            ToolChoice::Function(name) => (Kind::Tool, Some(name.as_ref())),
        };
        Self {
            kind,
            name,
            disable_parallel_tool_use: None,
        }
    }
}

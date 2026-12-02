use crate::llm::text::component::{Reasoning, ReasoningEffort};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(in crate::llm::text::protocol::anthropic::request) enum Thinking {
    Adaptive,
    Disabled,
    Enabled { budget_tokens: u32 },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ThinkingKind {
    Adaptive,
    Disabled,
    Enabled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct ThinkingInput {
    #[serde(rename = "type")]
    kind: ThinkingKind,
    budget_tokens: Option<u32>,
}

impl TryFrom<ThinkingInput> for Reasoning {
    type Error = &'static str;

    fn try_from(value: ThinkingInput) -> Result<Self, Self::Error> {
        let (enabled, max_tokens) = match (value.kind, value.budget_tokens) {
            (ThinkingKind::Adaptive, None) => (true, None),
            (ThinkingKind::Disabled, None) => (false, None),
            (ThinkingKind::Enabled, Some(budget)) if budget > 0 => (true, Some(budget)),
            _ => return Err("invalid Anthropic thinking settings"),
        };
        Ok(Self {
            enabled: Some(enabled),
            max_tokens,
            ..Self::default()
        })
    }
}

impl From<&Reasoning> for Thinking {
    fn from(value: &Reasoning) -> Self {
        match (value.enabled, value.max_tokens) {
            (Some(false), _) => Self::Disabled,
            (_, Some(budget_tokens)) => Self::Enabled { budget_tokens },
            _ => Self::Adaptive,
        }
    }
}

#[derive(serde::Serialize)]
pub(in crate::llm::text::protocol::anthropic::request) struct ReasoningOutput {
    effort: &'static str,
}

impl TryFrom<ReasoningEffort> for ReasoningOutput {
    type Error = ();

    fn try_from(value: ReasoningEffort) -> Result<Self, Self::Error> {
        Ok(Self {
            effort: match value {
                ReasoningEffort::Low => "low",
                ReasoningEffort::Medium => "medium",
                ReasoningEffort::High => "high",
                ReasoningEffort::XHigh => "xhigh",
                ReasoningEffort::Max => "max",
                ReasoningEffort::None | ReasoningEffort::Minimal => return Err(()),
            },
        })
    }
}

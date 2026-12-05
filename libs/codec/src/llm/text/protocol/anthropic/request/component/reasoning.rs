use crate::llm::text::component::{Reasoning, ReasoningDisplay, ReasoningEffort};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ThinkingKind {
    Adaptive,
    Disabled,
    Enabled,
    BetweenTools,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ReasoningDisplay", rename_all = "snake_case")]
enum Display {
    Summarized,
    Omitted,
    Updates,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct Thinking {
    #[serde(rename = "type")]
    kind: ThinkingKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display: Option<DisplayValue>,
}

#[derive(Deserialize, Serialize)]
struct DisplayValue(#[serde(with = "Display")] ReasoningDisplay);

impl TryFrom<Thinking> for Reasoning {
    type Error = &'static str;

    fn try_from(value: Thinking) -> Result<Self, Self::Error> {
        let (enabled, max_tokens, between_tools) = match (value.kind, value.budget_tokens) {
            (ThinkingKind::Adaptive, None) => (Some(true), None, false),
            (ThinkingKind::Disabled, None) if value.display.is_none() => (Some(false), None, false),
            (ThinkingKind::Enabled, Some(budget)) if budget > 0 => {
                (Some(true), Some(budget), false)
            }
            (ThinkingKind::BetweenTools, None) => (None, None, true),
            _ => return Err("invalid Anthropic thinking settings"),
        };
        Ok(Self {
            enabled,
            max_tokens,
            between_tools,
            display: value.display.map(|display| display.0),
            ..Self::default()
        })
    }
}

impl From<&Reasoning> for Thinking {
    fn from(value: &Reasoning) -> Self {
        let (kind, budget_tokens) = match (value.between_tools, value.enabled, value.max_tokens) {
            (true, _, _) => (ThinkingKind::BetweenTools, None),
            (_, Some(false), _) => (ThinkingKind::Disabled, None),
            (_, _, Some(budget)) => (ThinkingKind::Enabled, Some(budget)),
            _ => (ThinkingKind::Adaptive, None),
        };
        let display = if matches!(kind, ThinkingKind::Disabled) {
            None
        } else {
            value.display.map(DisplayValue)
        };
        Self {
            kind,
            budget_tokens,
            display,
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

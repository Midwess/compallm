use crate::llm::text::component::{Reasoning, ReasoningEffort};
use crate::llm::text::request::encoder::RequestEncodeError;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::llm::text::protocol::gemini::request) struct ThinkingSettings {
    pub(super) thinking_config: ThinkingConfig,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ThinkingConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_level: Option<Level>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_budget: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_thoughts: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Level {
    Minimal,
    Low,
    Medium,
    High,
}

impl TryFrom<ThinkingSettings> for Reasoning {
    type Error = &'static str;

    fn try_from(value: ThinkingSettings) -> Result<Self, Self::Error> {
        let config = value.thinking_config;
        let effort = config.thinking_level.map(|level| match level {
            Level::Minimal => ReasoningEffort::Minimal,
            Level::Low => ReasoningEffort::Low,
            Level::Medium => ReasoningEffort::Medium,
            Level::High => ReasoningEffort::High,
        });
        if effort.is_some() && config.thinking_budget.is_some() {
            return Err("conflicting Gemini thinking settings");
        }
        let (enabled, max_tokens) = match config.thinking_budget {
            Some(0) => (Some(false), None),
            Some(-1) => (Some(true), None),
            Some(budget) if budget > 0 => (None, Some(budget as u32)),
            Some(_) => return Err("invalid Gemini thinking budget"),
            None => (None, None),
        };
        let result = Self {
            enabled,
            effort,
            max_tokens,
            exclude: config.include_thoughts.map(|include| !include),
            ..Self::default()
        };
        if result == Self::default() {
            return Err("empty Gemini thinking settings");
        }
        Ok(result)
    }
}

impl TryFrom<Reasoning> for ThinkingSettings {
    type Error = RequestEncodeError;

    fn try_from(reasoning: Reasoning) -> Result<Self, Self::Error> {
        let thinking_level = match (reasoning.disabled(), reasoning.effort) {
            (true, _) => None,
            (false, None) => None,
            (false, Some(ReasoningEffort::Minimal)) => Some(Level::Minimal),
            (false, Some(ReasoningEffort::Low)) => Some(Level::Low),
            (false, Some(ReasoningEffort::Medium)) => Some(Level::Medium),
            (
                false,
                Some(ReasoningEffort::High | ReasoningEffort::XHigh | ReasoningEffort::Max),
            ) => Some(Level::High),
            _ => return Err(Self::Error::InvalidState),
        };
        let thinking_budget = if reasoning.disabled() {
            Some(0)
        } else {
            match (
                thinking_level.is_some(),
                reasoning.enabled,
                reasoning.max_tokens,
            ) {
                (true, None | Some(true), None) | (false, None, None) => None,
                (false, Some(false), None) => Some(0),
                (false, Some(true), None) => Some(-1),
                (false, None | Some(true), Some(budget)) if budget != 0 => {
                    Some(i32::try_from(budget).map_err(|_| Self::Error::InvalidState)?)
                }
                _ => return Err(Self::Error::InvalidState),
            }
        };
        Ok(Self {
            thinking_config: ThinkingConfig {
                thinking_level,
                thinking_budget,
                include_thoughts: reasoning.exclude.map(|exclude| !exclude),
            },
        })
    }
}

use crate::llm::text::component::ReasoningEffort;
use crate::llm::text::request::encoder::RequestEncodeError;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::llm::text::protocol::gemini::request) struct GenerationConfig {
    thinking_config: ThinkingConfig,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ThinkingConfig {
    thinking_level: &'static str,
}

impl TryFrom<ReasoningEffort> for GenerationConfig {
    type Error = RequestEncodeError;

    fn try_from(effort: ReasoningEffort) -> Result<Self, Self::Error> {
        let thinking_level = match effort {
            ReasoningEffort::Minimal => "MINIMAL",
            ReasoningEffort::Low => "LOW",
            ReasoningEffort::Medium => "MEDIUM",
            ReasoningEffort::High => "HIGH",
            _ => return Err(RequestEncodeError::InvalidState),
        };
        Ok(Self {
            thinking_config: ThinkingConfig { thinking_level },
        })
    }
}

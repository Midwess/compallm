use crate::llm::text::component::ReasoningEffort;
pub(in crate::llm::text::protocol::openai_response::request) struct EffortWire;
impl EffortWire {
    pub(in crate::llm::text::protocol::openai_response::request) fn parse(
        value: &str,
    ) -> Option<ReasoningEffort> {
        Some(match value {
            "none" => ReasoningEffort::None,
            "minimal" => ReasoningEffort::Minimal,
            "low" => ReasoningEffort::Low,
            "medium" => ReasoningEffort::Medium,
            "high" => ReasoningEffort::High,
            "xhigh" => ReasoningEffort::XHigh,
            "max" => ReasoningEffort::Max,
            _ => return None,
        })
    }
    pub(in crate::llm::text::protocol::openai_response::request) fn name(
        value: ReasoningEffort,
    ) -> Option<&'static str> {
        Some(match value {
            ReasoningEffort::None => "none",
            ReasoningEffort::Minimal => "minimal",
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
            ReasoningEffort::XHigh => "xhigh",
            ReasoningEffort::Max => "max",
        })
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::openai_response::request) struct ReasoningInput<'a> {
    #[serde(borrow)]
    pub effort: &'a str,
}
#[derive(serde::Serialize)]
pub(in crate::llm::text::protocol::openai_response::request) struct ReasoningOutput {
    pub effort: &'static str,
}

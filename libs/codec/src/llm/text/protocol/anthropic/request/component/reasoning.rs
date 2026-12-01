use crate::llm::text::component::ReasoningEffort;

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

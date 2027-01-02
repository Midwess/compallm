use crate::llm::text::component::IncompleteReason;
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize};

/// Whether OpenAI ran the item itself, so the client has nothing to do with it.
pub(in crate::llm::text) fn is_hosted_item(kind: &str) -> bool {
    matches!(
        kind,
        "web_search_call"
            | "file_search_call"
            | "code_interpreter_call"
            | "mcp_call"
            | "mcp_list_tools"
            | "tool_search_call"
            | "tool_search_output"
            | "compaction"
    )
}

#[derive(Deserialize)]
pub(super) struct IncompleteWire<'a> {
    #[serde(borrow)]
    pub reason: Option<Text<'a>>,
}

impl<'a> From<Option<&'a str>> for IncompleteReason<&'a str> {
    fn from(value: Option<&'a str>) -> Self {
        match value {
            Some("max_output_tokens") => Self::OutputLimit,
            Some("content_filter") => Self::ContentFilter,
            Some(reason) => Self::Other(reason),
            None => Self::Unspecified,
        }
    }
}

#[derive(Serialize)]
pub(super) struct IncompleteOutput<'a> {
    reason: Option<&'a str>,
}

impl<'a, S: AsRef<str>> From<&'a IncompleteReason<S>> for IncompleteOutput<'a> {
    fn from(reason: &'a IncompleteReason<S>) -> Self {
        Self {
            reason: match reason {
                IncompleteReason::OutputLimit => Some("max_output_tokens"),
                IncompleteReason::ContentFilter => Some("content_filter"),
                IncompleteReason::Other(reason) => Some(reason.as_ref()),
                IncompleteReason::Unspecified => None,
            },
        }
    }
}

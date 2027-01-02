use crate::llm::text::component::{IncompleteReason, ResponseChoice};

/// Why a response ended, in the terms that every format can express.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::llm::text) enum Finish {
    Stop,
    Length,
    ToolCalls,
    ContentFilter,
}

impl From<&str> for Finish {
    fn from(reason: &str) -> Self {
        match reason {
            "length"
            | "max_tokens"
            | "max_output_tokens"
            | "model_context_window_exceeded"
            | "MAX_TOKENS"
            | "CONTINUATION" => Self::Length,
            "tool_calls" | "tool_use" | "function_call" => Self::ToolCalls,
            "content_filter" | "refusal" | "SAFETY" | "RECITATION" | "LANGUAGE" | "OTHER"
            | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "ESCALATION" | "NO_IMAGE" => {
                Self::ContentFilter
            }
            reason if reason.starts_with("IMAGE_") => Self::ContentFilter,
            _ => Self::Stop,
        }
    }
}

impl<S: AsRef<str>> From<&IncompleteReason<S>> for Finish {
    fn from(reason: &IncompleteReason<S>) -> Self {
        match reason {
            IncompleteReason::OutputLimit | IncompleteReason::Unspecified => Self::Length,
            IncompleteReason::ContentFilter => Self::ContentFilter,
            IncompleteReason::Other(reason) => reason.as_ref().into(),
        }
    }
}

impl Finish {
    pub(in crate::llm::text) fn of<T, S: AsRef<str>>(
        choice: &ResponseChoice<T, S>,
    ) -> Option<Self> {
        choice
            .finish_reason
            .as_ref()
            .or(choice.native_finish_reason.as_ref())
            .map(|reason| reason.as_ref().into())
    }

    /// Some providers report an ordinary stop for a response that has tool calls.
    pub(in crate::llm::text) fn with_calls(self, calls: bool) -> Self {
        if calls && self == Self::Stop {
            Self::ToolCalls
        } else {
            self
        }
    }

    /// Reports a refusal in formats that have no field for its text.
    pub(in crate::llm::text) fn with_refusal(self, refused: bool) -> Self {
        if refused && self == Self::Stop {
            Self::ContentFilter
        } else {
            self
        }
    }

    pub(in crate::llm::text) fn name(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Length => "length",
            Self::ToolCalls => "tool_calls",
            Self::ContentFilter => "content_filter",
        }
    }

    pub(in crate::llm::text) fn incomplete(self) -> Option<IncompleteReason> {
        match self {
            Self::Stop | Self::ToolCalls => None,
            Self::Length => Some(IncompleteReason::OutputLimit),
            Self::ContentFilter => Some(IncompleteReason::ContentFilter),
        }
    }
}

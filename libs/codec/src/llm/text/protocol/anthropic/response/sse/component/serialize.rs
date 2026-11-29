use super::super::super::wire::{ErrorOutput, UsageOutput};
use crate::llm::text::component::{ResponseError, ResponseMetadata};
use serde::Serialize;

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(in crate::llm::text::protocol::anthropic::response::sse) enum EventOutput<'a> {
    MessageStart {
        message: MessageOutput<'a>,
    },
    ContentBlockStart {
        index: u32,
        content_block: TextOutput<'a>,
    },
    ContentBlockDelta {
        index: u32,
        delta: TextOutput<'a>,
    },
    ContentBlockStop {
        index: u32,
    },
    MessageDelta {
        delta: StopOutput,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<UsageOutput>,
    },
    MessageStop,
    Error {
        error: ErrorOutput<'a>,
    },
}

impl<'a> EventOutput<'a> {
    pub(in crate::llm::text::protocol::anthropic::response::sse) fn start<S: AsRef<str>>(
        metadata: &'a ResponseMetadata<S>,
    ) -> Self {
        Self::MessageStart {
            message: MessageOutput {
                id: metadata.id.as_ref(),
                kind: "message",
                role: "assistant",
                model: metadata.model.as_ref(),
                content: [],
                stop_reason: None,
                stop_sequence: None,
            },
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn block_start(
        index: u32,
    ) -> Self {
        Self::ContentBlockStart {
            index,
            content_block: TextOutput {
                kind: "text",
                text: "",
            },
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn text(
        index: u32,
        text: &'a str,
    ) -> Self {
        Self::ContentBlockDelta {
            index,
            delta: TextOutput {
                kind: "text_delta",
                text,
            },
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn delta(
        stop_reason: Option<&'static str>,
        usage: Option<UsageOutput>,
    ) -> Self {
        Self::MessageDelta {
            delta: StopOutput {
                stop_reason,
                stop_sequence: None,
            },
            usage,
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn error<S: AsRef<str>>(
        error: &'a ResponseError<S>,
    ) -> Self {
        Self::Error {
            error: ErrorOutput::from(error),
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn header(&self) -> &'static [u8] {
        match self {
            Self::MessageStart { .. } => b"event: message_start\n",
            Self::ContentBlockStart { .. } => b"event: content_block_start\n",
            Self::ContentBlockDelta { .. } => b"event: content_block_delta\n",
            Self::ContentBlockStop { .. } => b"event: content_block_stop\n",
            Self::MessageDelta { .. } => b"event: message_delta\n",
            Self::MessageStop => b"event: message_stop\n",
            Self::Error { .. } => b"event: error\n",
        }
    }
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::anthropic::response::sse) struct MessageOutput<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    role: &'static str,
    model: &'a str,
    content: [(); 0],
    stop_reason: Option<&'static str>,
    stop_sequence: Option<&'static str>,
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::anthropic::response::sse) struct TextOutput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::anthropic::response::sse) struct StopOutput {
    stop_reason: Option<&'static str>,
    stop_sequence: Option<&'static str>,
}

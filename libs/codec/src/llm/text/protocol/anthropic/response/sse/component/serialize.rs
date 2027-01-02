use super::super::super::wire::{ErrorOutput, ThinkingOutput, UsageOutput};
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
        content_block: BlockOutput<'a>,
    },
    #[serde(rename = "content_block_start")]
    HostedBlockStart {
        index: u32,
        content_block: crate::json::JsonView<&'a str>,
    },
    ContentBlockDelta {
        index: u32,
        delta: BlockOutput<'a>,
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
    pub(in crate::llm::text::protocol::anthropic::response::sse) fn citation(
        index: u32,
        citation: crate::json::JsonView<&'a str>,
    ) -> Self {
        Self::ContentBlockDelta {
            index,
            delta: BlockOutput::Citation {
                kind: "citations_delta",
                citation,
            },
        }
    }
    pub(in crate::llm::text::protocol::anthropic::response::sse) fn thinking_start(
        index: u32,
        data: Option<&'a str>,
    ) -> Self {
        let content_block = match data {
            Some(data) => ThinkingOutput::RedactedThinking { data },
            None => ThinkingOutput::Thinking {
                thinking: "",
                signature: "",
            },
        };
        Self::ContentBlockStart {
            index,
            content_block: BlockOutput::Thinking(content_block),
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn thinking(
        index: u32,
        thinking: &'a str,
    ) -> Self {
        Self::ContentBlockDelta {
            index,
            delta: BlockOutput::ThinkingDelta {
                kind: "thinking_delta",
                thinking,
            },
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn signature(
        index: u32,
        signature: &'a str,
    ) -> Self {
        Self::ContentBlockDelta {
            index,
            delta: BlockOutput::Signature {
                kind: "signature_delta",
                signature,
            },
        }
    }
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
                // The final message delta carries the cumulative counts.
                usage: UsageOutput::default(),
            },
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn block_start(
        index: u32,
    ) -> Self {
        Self::ContentBlockStart {
            index,
            content_block: BlockOutput::Text {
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
            delta: BlockOutput::Text {
                kind: "text_delta",
                text,
            },
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn tool_start(
        index: u32,
        id: &'a str,
        name: &'a str,
    ) -> Self {
        Self::ContentBlockStart {
            index,
            content_block: BlockOutput::Tool {
                kind: "tool_use",
                id,
                name,
                input: EmptyInput {},
            },
        }
    }

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn arguments(
        index: u32,
        partial_json: &'a str,
    ) -> Self {
        Self::ContentBlockDelta {
            index,
            delta: BlockOutput::Arguments {
                kind: "input_json_delta",
                partial_json,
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

    pub(in crate::llm::text::protocol::anthropic::response::sse) fn name(&self) -> &'static str {
        match self {
            Self::MessageStart { .. } => "message_start",
            Self::ContentBlockStart { .. } | Self::HostedBlockStart { .. } => "content_block_start",
            Self::ContentBlockDelta { .. } => "content_block_delta",
            Self::ContentBlockStop { .. } => "content_block_stop",
            Self::MessageDelta { .. } => "message_delta",
            Self::MessageStop => "message_stop",
            Self::Error { .. } => "error",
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
    usage: UsageOutput,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(in crate::llm::text::protocol::anthropic::response::sse) enum BlockOutput<'a> {
    Citation {
        #[serde(rename = "type")]
        kind: &'static str,
        citation: crate::json::JsonView<&'a str>,
    },
    Thinking(ThinkingOutput<'a>),
    ThinkingDelta {
        #[serde(rename = "type")]
        kind: &'static str,
        thinking: &'a str,
    },
    Signature {
        #[serde(rename = "type")]
        kind: &'static str,
        signature: &'a str,
    },
    Text {
        #[serde(rename = "type")]
        kind: &'static str,
        text: &'a str,
    },
    Tool {
        #[serde(rename = "type")]
        kind: &'static str,
        id: &'a str,
        name: &'a str,
        input: EmptyInput,
    },
    Arguments {
        #[serde(rename = "type")]
        kind: &'static str,
        partial_json: &'a str,
    },
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::anthropic::response::sse) struct EmptyInput {}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::anthropic::response::sse) struct StopOutput {
    stop_reason: Option<&'static str>,
    stop_sequence: Option<&'static str>,
}

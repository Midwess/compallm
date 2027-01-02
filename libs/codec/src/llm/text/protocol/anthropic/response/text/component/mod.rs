use super::super::wire::{StopReason, ThinkingOutput};
use crate::json::{JsonArgument, JsonArrayView, JsonObjectView, JsonView};
use crate::llm::text::component::{
    CitationFormat, FunctionCall, ReasoningDetail, ReasoningDetailContent, TextResponseComponent,
    ToolCall, ToolType,
};
use crate::llm::text::protocol::openai_response::response::is_hosted_item;
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize, Serializer};

/// Whether `block` is a block of a tool that Anthropic ran itself.
pub(in crate::llm::text::protocol::anthropic::response) fn is_hosted_tool_block(
    block: JsonView<&str>,
) -> bool {
    block.member("type").is_some_and(|kind| {
        kind.decode_string(&mut [0; 64])
            .is_ok_and(|kind| StopReason::is_hosted_tool_kind(kind) && !is_hosted_item(kind))
    })
}

#[derive(Deserialize)]
pub(super) struct Block<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    text: Option<Text<'a>>,
    #[serde(borrow)]
    citations: Option<JsonArrayView<'a>>,
    #[serde(borrow)]
    id: Option<Text<'a>>,
    #[serde(borrow)]
    name: Option<Text<'a>>,
    #[serde(borrow)]
    input: Option<JsonObjectView<'a>>,
    #[serde(borrow)]
    thinking: Option<Text<'a>>,
    #[serde(borrow)]
    signature: Option<Text<'a>>,
    #[serde(borrow)]
    data: Option<Text<'a>>,
}

impl<'a> TryFrom<Block<'a>> for TextResponseComponent<&'a str> {
    type Error = &'static str;

    fn try_from(block: Block<'a>) -> Result<Self, &'static str> {
        match block.kind {
            "text" => {
                let Text(text) = block.text.ok_or("missing block text")?;
                match block.citations {
                    Some(JsonArrayView(citations))
                        if citations
                            .items()
                            .is_some_and(|mut items| items.next().is_some()) =>
                    {
                        if !citations.items().is_some_and(|mut items| {
                            items.all(|citation| citation.as_ref().starts_with('{'))
                        }) {
                            return Err("expected citation objects");
                        }
                        Ok(Self::AnnotatedTextBlock {
                            text,
                            citations,
                            format: CitationFormat::Anthropic,
                        })
                    }
                    _ => Ok(Self::TextBlock(text)),
                }
            }
            "tool_use" => {
                let id = block
                    .id
                    .map(|Text(id)| id)
                    .filter(|id| !id.is_empty())
                    .ok_or("missing tool id")?;
                let name = block
                    .name
                    .map(|Text(name)| name)
                    .filter(|name| !name.is_empty())
                    .ok_or("missing tool name")?;
                let input = block
                    .input
                    .map(|value| value.0)
                    .ok_or("missing tool input object")?;
                Ok(Self::ToolCall(ToolCall {
                    id,
                    kind: ToolType::Function,
                    function: FunctionCall {
                        name,
                        arguments: JsonArgument::Value(input),
                    },
                }))
            }
            "thinking" | "redacted_thinking" => {
                let content = if block.kind == "thinking" {
                    let Text(text) = block.thinking.ok_or("missing thinking text")?;
                    let Text(signature) = block.signature.ok_or("missing thinking signature")?;
                    ReasoningDetailContent::Text {
                        text,
                        signature: Some(signature),
                    }
                } else {
                    let Text(data) = block.data.ok_or("missing redacted thinking data")?;
                    ReasoningDetailContent::Encrypted { data }
                };
                Ok(Self::ReasoningBlock(ReasoningDetail {
                    content,
                    id: None,
                    format: Some(crate::llm::text::protocol::anthropic::THINKING_FORMAT),
                    index: None,
                }))
            }
            _ => Err("unsupported Anthropic response block"),
        }
    }
}

/// One block of a message that is ready to write.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum ContentBlock {
    Text {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        citations: Option<JsonView>,
    },
    ToolUse {
        id: String,
        name: String,
        input: JsonView,
    },
    #[serde(untagged)]
    Thinking(ThinkingBlock),
    #[serde(untagged)]
    Hosted(JsonView),
}

pub(super) struct ThinkingBlock(pub ReasoningDetail);

impl Serialize for ThinkingBlock {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        match &self.0.content {
            ReasoningDetailContent::Text { text, signature } => ThinkingOutput::Thinking {
                thinking: text,
                // Only Anthropic signs its thinking.
                signature: signature.as_deref().unwrap_or_default(),
            },
            ReasoningDetailContent::Summary { summary } => ThinkingOutput::Thinking {
                thinking: summary,
                signature: "",
            },
            ReasoningDetailContent::Encrypted { data } => ThinkingOutput::RedactedThinking { data },
        }
        .serialize(serializer)
    }
}

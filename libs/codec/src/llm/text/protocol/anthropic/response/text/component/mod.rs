use crate::json::{JsonArgument, JsonArrayView, JsonObjectView, JsonView};
use crate::llm::text::component::{
    CitationFormat, Collection, Content, FunctionCall, Message, ReasoningDetail,
    ReasoningDetailContent, TextResponseComponent, ToolCall, ToolType,
};
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize};

impl Block<'_> {
    pub(super) fn is_hosted_tool_block(view: JsonView<&str>) -> bool {
        let Some(kind) = view
            .members()
            .into_iter()
            .flatten()
            .find_map(|(key, value)| {
                (key.decode_string(&mut [0; 4]).ok() == Some("type")).then_some(value)
            })
        else {
            return false;
        };
        kind.decode_string(&mut [0; 64])
            .is_ok_and(super::super::wire::StopReason::is_hosted_tool_kind)
    }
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
                    format: Some("anthropic-claude-v1"),
                    index: None,
                }))
            }
            _ => Err("unsupported Anthropic response block"),
        }
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a ReasoningDetail<S>> for ThinkingOutput<'a> {
    type Error = crate::encoder::EncoderError;

    fn try_from(detail: &'a ReasoningDetail<S>) -> Result<Self, Self::Error> {
        use crate::encoder::EncoderError;
        if detail.format.as_ref().map(AsRef::as_ref) != Some("anthropic-claude-v1") {
            return Err(EncoderError::Unsupported("non-Anthropic thinking format"));
        }
        match &detail.content {
            ReasoningDetailContent::Text {
                text,
                signature: Some(signature),
            } => Ok(Self::Thinking {
                thinking: text.as_ref(),
                signature: signature.as_ref(),
            }),
            ReasoningDetailContent::Encrypted { data } => Ok(Self::RedactedThinking {
                data: data.as_ref(),
            }),
            _ => Err(EncoderError::Unsupported(
                "expected signed or redacted thinking",
            )),
        }
    }
}

#[derive(Serialize)]
pub(super) struct ToolOutput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    name: &'a str,
    input: JsonView<&'a str>,
}

impl<'a, S: AsRef<str>> TryFrom<&'a ToolCall<S>> for ToolOutput<'a> {
    type Error = crate::encoder::EncoderError;

    fn try_from(call: &'a ToolCall<S>) -> Result<Self, Self::Error> {
        use crate::encoder::EncoderError;
        let id = call.id.as_ref();
        let name = call.function.name.as_ref();
        if id.is_empty() || name.is_empty() {
            return Err(EncoderError::InvalidInput("missing tool id or name"));
        }
        let input = match &call.function.arguments {
            JsonArgument::Value(input) => input.borrowed(),
            JsonArgument::Text(input) => JsonView::try_from(input.as_ref())
                .map_err(|_| EncoderError::InvalidInput("invalid tool input JSON"))?,
        };
        if !input.as_ref().trim_ascii().starts_with('{') {
            return Err(EncoderError::InvalidInput(
                "tool input must be a JSON object",
            ));
        }
        Ok(Self {
            kind: "tool_use",
            id,
            name,
            input,
        })
    }
}

pub(super) struct ContentOutput<'a, S>(pub &'a Message<S>);

#[derive(Serialize)]
pub(super) struct BlockOutput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    citations: Option<JsonView<&'a str>>,
}

impl<'a> From<&'a str> for BlockOutput<'a> {
    fn from(text: &'a str) -> Self {
        Self {
            kind: "text",
            text,
            citations: None,
        }
    }
}

impl<'a> BlockOutput<'a> {
    pub(super) fn annotated(
        text: &'a str,
        citations: JsonView<&'a str>,
    ) -> Result<Self, crate::encoder::EncoderError> {
        if !citations
            .items()
            .is_some_and(|mut items| items.all(|citation| citation.as_ref().starts_with('{')))
        {
            return Err(crate::encoder::EncoderError::InvalidInput(
                "expected citation objects",
            ));
        }
        Ok(Self {
            kind: "text",
            text,
            citations: Some(citations),
        })
    }
}

impl<S: AsRef<str>> Serialize for ContentOutput<'_, S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use crate::llm::text::component::ObjectMessage;
        use crate::llm::text::protocol::anthropic::request::Native;
        use serde::ser::Error;
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(None)?;
        if let Some(reasoning) = &self.0.reasoning_details {
            let details = match reasoning {
                Collection::Single(detail) => std::slice::from_ref(detail),
                Collection::Owned(details) => details.as_slice(),
                Collection::View(view) => {
                    Native::write_reasoning(&mut seq, view.borrowed())?;
                    &[]
                }
            };
            for detail in details {
                seq.serialize_element(
                    &ThinkingOutput::try_from(detail).map_err(T::Error::custom)?,
                )?;
            }
        }
        let mut write = |part: &ObjectMessage<S>| match part {
            ObjectMessage::Text { text } => {
                seq.serialize_element(&BlockOutput::from(text.as_ref()))
            }
            ObjectMessage::AnnotatedText {
                text,
                citations,
                format: CitationFormat::Anthropic,
            } => {
                let block = BlockOutput::annotated(text.as_ref(), citations.borrowed())
                    .map_err(serde::ser::Error::custom)?;
                seq.serialize_element(&block)
            }
            _ => Err(serde::ser::Error::custom("unsupported citation format")),
        };
        match &self.0.content {
            None | Some(Content::Null) => {}
            Some(Content::TextBlocksView(_)) => {
                return Err(serde::ser::Error::custom(
                    "tool-result blocks are not response content",
                ));
            }
            Some(Content::Text(text)) => {
                seq.serialize_element(&BlockOutput::from(text.as_ref()))?
            }
            Some(Content::Object(part)) => write(part)?,
            Some(Content::Array(parts)) => {
                for part in parts {
                    write(part)?;
                }
            }
        }
        if let Some(calls) = &self.0.tool_calls {
            let calls = match calls {
                Collection::Single(call) => std::slice::from_ref(call),
                Collection::Owned(calls) => calls.as_slice(),
                Collection::View(view) => {
                    Native::write_calls(&mut seq, view.borrowed())?;
                    &[]
                }
            };
            for call in calls {
                seq.serialize_element(&ToolOutput::try_from(call).map_err(T::Error::custom)?)?;
            }
        }
        seq.end()
    }
}
use super::super::wire::ThinkingOutput;

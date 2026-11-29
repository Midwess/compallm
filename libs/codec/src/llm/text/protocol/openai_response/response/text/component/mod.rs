use crate::json::JsonView;
use crate::llm::text::component::{
    Content, Message, ObjectMessage, ResponseMessage, ResponseUsage, Role,
};
use compallm_serde_rules::borrowed::Text;
use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

#[derive(Deserialize)]
pub(super) struct OutputWire<'a> {
    #[serde(borrow)]
    id: Option<Text<'a>>,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    role: Option<Text<'a>>,
    #[serde(borrow)]
    status: Option<Text<'a>>,
    #[serde(default, borrow, deserialize_with = "Parts::deserialize")]
    content: Option<Parts<'a>>,
}

impl<'a> TryFrom<OutputWire<'a>> for ResponseMessage<&'a str> {
    type Error = &'static str;

    fn try_from(value: OutputWire<'a>) -> Result<Self, Self::Error> {
        if value.kind != "message" || !matches!(value.role, Some(Text("assistant"))) {
            return Err("only assistant output messages are supported");
        }
        if !matches!(value.status, None | Some(Text("completed"))) {
            return Err("output message is not completed");
        }
        let id = value
            .id
            .map(|Text(id)| id)
            .filter(|id| !id.is_empty())
            .ok_or("missing output item id")?;
        let parts = value.content.ok_or("missing output content")?;
        Ok(Self {
            id: Some(id),
            message: Message {
                role: Role::Assistant,
                content: parts.content,
                tool_calls: None,
                tool_call_id: None,
                reasoning: None,
                reasoning_content: None,
                reasoning_details: None,
            },
            refusal: parts.refusal,
        })
    }
}

#[derive(Default)]
struct Parts<'a> {
    content: Option<Content<&'a str>>,
    refusal: Option<&'a str>,
}

#[derive(Deserialize)]
struct Part<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    text: Option<Text<'a>>,
    #[serde(borrow)]
    refusal: Option<Text<'a>>,
    #[serde(rename = "annotations")]
    _annotations: Option<[(); 0]>,
    #[serde(rename = "logprobs")]
    _logprobs: Option<[(); 0]>,
}

struct PartVisitor;

impl Parts<'_> {
    fn deserialize<'de, D: Deserializer<'de>>(decoder: D) -> Result<Option<Parts<'de>>, D::Error> {
        decoder.deserialize_seq(PartVisitor).map(Some)
    }
}

impl<'de> Visitor<'de> for PartVisitor {
    type Value = Parts<'de>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an array of output text or refusal parts")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut parts = Parts::default();
        while let Some(part) = seq.next_element::<Part<'de>>()? {
            match (part.kind, part.text, part.refusal) {
                ("output_text", Some(Text(text)), None) if parts.refusal.is_none() => {
                    parts.content = Some(match parts.content.take() {
                        None => Content::Text(text),
                        Some(Content::Text(first)) => Content::Array(vec![
                            ObjectMessage::Text { text: first },
                            ObjectMessage::Text { text },
                        ]),
                        Some(Content::Array(mut values)) => {
                            values.push(ObjectMessage::Text { text });
                            Content::Array(values)
                        }
                        _ => unreachable!(),
                    });
                }
                ("refusal", None, Some(Text(refusal)))
                    if parts.refusal.is_none() && parts.content.is_none() =>
                {
                    parts.refusal = Some(refusal);
                }
                _ => return Err(A::Error::custom("unsupported Responses output content")),
            }
        }
        Ok(parts)
    }
}

#[derive(Deserialize)]
pub(in crate::llm::text::protocol::openai_response::response) struct UsageWire<'a> {
    input_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
    #[serde(borrow)]
    input_tokens_details: Option<JsonView<&'a str>>,
    #[serde(borrow)]
    output_tokens_details: Option<JsonView<&'a str>>,
}

impl<'a> From<UsageWire<'a>> for ResponseUsage<&'a str> {
    fn from(usage: UsageWire<'a>) -> Self {
        Self {
            prompt_tokens: usage.input_tokens,
            completion_tokens: usage.output_tokens,
            total_tokens: usage.total_tokens,
            cost: None,
            is_byok: None,
            prompt_tokens_details: usage.input_tokens_details,
            completion_tokens_details: usage.output_tokens_details,
            cost_details: None,
        }
    }
}

#[derive(Deserialize)]
pub(in crate::llm::text::protocol::openai_response::response) struct ErrorWire<'a> {
    pub message: &'a str,
}

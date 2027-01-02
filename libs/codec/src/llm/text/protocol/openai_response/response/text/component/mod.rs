use crate::json::{JsonArgument, JsonArrayView, JsonView};
use crate::llm::text::component::{
    CitationFormat, Collection, CompletionTokensDetails, Content, FunctionCall, Message,
    ObjectMessage, PromptTokensDetails, ReasoningDetail, ReasoningDetailContent, ResponseMessage,
    ResponseUsage, Role, ToolCall, ToolType,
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
    #[serde(borrow)]
    call_id: Option<Text<'a>>,
    #[serde(borrow)]
    name: Option<Text<'a>>,
    #[serde(borrow)]
    arguments: Option<JsonArgument<&'a str>>,
    #[serde(default, borrow, deserialize_with = "SummaryVisitor::deserialize")]
    summary: Option<Collection<ReasoningDetail<&'a str>, &'a str>>,
    #[serde(borrow)]
    encrypted_content: Option<Text<'a>>,
}

impl<'a> TryFrom<OutputWire<'a>> for ResponseMessage<&'a str> {
    type Error = &'static str;

    fn try_from(value: OutputWire<'a>) -> Result<Self, Self::Error> {
        let incomplete = match value.status {
            None | Some(Text("completed")) => false,
            Some(Text("incomplete"))
                if matches!(value.kind, "message" | "function_call" | "reasoning") =>
            {
                true
            }
            _ => return Err("unsupported output item status"),
        };
        let id = value
            .id
            .map(|Text(id)| id)
            .filter(|id| !id.is_empty())
            .ok_or("missing output item id")?;
        let (parts, tool_calls, reasoning_details) = match value.kind {
            "message" if matches!(value.role, Some(Text("assistant"))) => {
                (value.content.ok_or("missing output content")?, None, None)
            }
            "function_call" => {
                let Text(call_id) = value
                    .call_id
                    .filter(|Text(id)| !id.is_empty())
                    .ok_or("missing function call id")?;
                let Text(name) = value
                    .name
                    .filter(|Text(name)| !name.is_empty())
                    .ok_or("missing function name")?;
                let arguments = value.arguments.ok_or("missing function arguments")?;
                (
                    Parts::default(),
                    Some(Collection::Single(ToolCall {
                        id: call_id,
                        kind: ToolType::Function,
                        function: FunctionCall { name, arguments },
                    })),
                    None,
                )
            }
            "reasoning" => {
                let details = match value.summary {
                    Some(summary) if !summary.is_empty() => summary,
                    // Open models report their reasoning text instead of a summary.
                    _ => Collection::Owned(value.content.unwrap_or_default().reasoning),
                };
                let details = if let Some(Text(data)) = value.encrypted_content {
                    let mut encrypted =
                        SummaryVisitor::detail(ReasoningDetailContent::Encrypted { data });
                    encrypted.id = Some(id);
                    match details {
                        Collection::Owned(mut details) if !details.is_empty() => {
                            details.push(encrypted);
                            Collection::Owned(details)
                        }
                        Collection::Single(detail) => Collection::Owned(vec![detail, encrypted]),
                        _ => Collection::Single(encrypted),
                    }
                } else {
                    match details {
                        Collection::Single(mut detail) => {
                            detail.id = Some(id);
                            Collection::Single(detail)
                        }
                        Collection::Owned(mut details) => {
                            if let Some(detail) = details.first_mut() {
                                detail.id = Some(id);
                            }
                            Collection::Owned(details)
                        }
                        other => other,
                    }
                };
                (Parts::default(), None, Some(details))
            }
            _ => return Err("unsupported Responses API output item"),
        };
        Ok(Self {
            id: Some(id),
            incomplete,
            message: Message {
                role: Role::Assistant,
                content: parts.content,
                tool_calls,
                tool_call_id: None,
                reasoning: None,
                reasoning_content: None,
                reasoning_details,
            },
            refusal: parts.refusal,
            audio: None,
            annotations: None,
            gemini_grounding: None,
        })
    }
}

#[derive(Deserialize)]
struct Summary<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    text: &'a str,
}

struct SummaryVisitor;

impl SummaryVisitor {
    fn detail(content: ReasoningDetailContent<&str>) -> ReasoningDetail<&str> {
        ReasoningDetail {
            id: None,
            format: Some("openai-responses-v1"),
            index: None,
            content,
        }
    }

    fn deserialize<'de, D: Deserializer<'de>>(
        decoder: D,
    ) -> Result<Option<Collection<ReasoningDetail<&'de str>, &'de str>>, D::Error> {
        decoder.deserialize_seq(Self).map(Some)
    }
}

impl<'de> Visitor<'de> for SummaryVisitor {
    type Value = Collection<ReasoningDetail<&'de str>, &'de str>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an array of reasoning summaries")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut output = Collection::Owned(Vec::new());
        while let Some(summary) = seq.next_element::<Summary<'de>>()? {
            if summary.kind != "summary_text" {
                return Err(A::Error::custom("unsupported reasoning summary type"));
            }
            let detail = Self::detail(ReasoningDetailContent::Summary {
                summary: summary.text,
            });
            output = match output {
                Collection::Owned(values) if values.is_empty() => Collection::Single(detail),
                Collection::Single(first) => Collection::Owned(vec![first, detail]),
                Collection::Owned(mut values) => {
                    values.push(detail);
                    Collection::Owned(values)
                }
                Collection::View(_) => unreachable!(),
            };
        }
        Ok(output)
    }
}

#[derive(Default)]
struct Parts<'a> {
    content: Option<Content<&'a str>>,
    refusal: Option<&'a str>,
    reasoning: Vec<ReasoningDetail<&'a str>>,
}

#[derive(Deserialize)]
struct Part<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    text: Option<Text<'a>>,
    #[serde(borrow)]
    refusal: Option<Text<'a>>,
    #[serde(borrow)]
    annotations: Option<JsonArrayView<'a>>,
    #[serde(borrow)]
    logprobs: Option<JsonArrayView<'a>>,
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
                    let annotations = if let Some(JsonArrayView(citations)) = part.annotations {
                        let mut annotations = citations
                            .items()
                            .ok_or_else(|| A::Error::custom("expected annotations array"))?;
                        if let Some(first) = annotations.next() {
                            if !first.as_ref().starts_with('{')
                                || !annotations.all(|value| value.as_ref().starts_with('{'))
                            {
                                return Err(A::Error::custom("expected annotation objects"));
                            }
                            Some(citations)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let part = match (part.logprobs.map(|value| value.0), annotations) {
                        (Some(logprobs), citations)
                            if logprobs
                                .items()
                                .is_some_and(|mut items| items.next().is_some()) =>
                        {
                            if !logprobs.items().is_some_and(|mut items| {
                                items.all(|item| item.as_ref().starts_with('{'))
                            }) {
                                return Err(A::Error::custom("expected logprob objects"));
                            }
                            ObjectMessage::ScoredText {
                                text,
                                citations,
                                logprobs,
                                format: CitationFormat::OpenAIResponses,
                            }
                        }
                        (_, Some(citations)) => ObjectMessage::AnnotatedText {
                            text,
                            citations,
                            format: CitationFormat::OpenAIResponses,
                        },
                        _ => ObjectMessage::Text { text },
                    };
                    parts.content = Some(match parts.content.take() {
                        None => match part {
                            ObjectMessage::Text { text } => Content::Text(text),
                            _ => Content::Object(part),
                        },
                        Some(Content::Text(first)) => {
                            Content::Array(vec![ObjectMessage::Text { text: first }, part])
                        }
                        Some(Content::Object(first)) => Content::Array(vec![first, part]),
                        Some(Content::Array(mut values)) => {
                            values.push(part);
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
                ("reasoning_text", Some(Text(text)), None) => {
                    parts
                        .reasoning
                        .push(SummaryVisitor::detail(ReasoningDetailContent::Text {
                            text,
                            signature: None,
                        }));
                }
                _ => return Err(A::Error::custom("unsupported Responses output content")),
            }
        }
        Ok(parts)
    }
}

#[derive(Deserialize)]
pub(in crate::llm::text) struct UsageWire<'a> {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: Option<u64>,
    #[serde(borrow)]
    pub input_tokens_details: Option<JsonView<&'a str>>,
    #[serde(borrow)]
    pub output_tokens_details: Option<JsonView<&'a str>>,
}

impl<'a> From<UsageWire<'a>> for ResponseUsage<&'a str> {
    fn from(usage: UsageWire<'a>) -> Self {
        Self {
            prompt_tokens: usage.input_tokens,
            completion_tokens: usage.output_tokens,
            total_tokens: 0,
            cost: None,
            is_byok: None,
            prompt_tokens_details: usage
                .input_tokens_details
                .map(PromptTokensDetails::Reported),
            completion_tokens_details: usage
                .output_tokens_details
                .map(CompletionTokensDetails::Reported),
            timing: None,
            cost_details: None,
        }
        .with_reported_total(usage.total_tokens)
    }
}

#[derive(Deserialize)]
pub(in crate::llm::text::protocol::openai_response::response) struct ErrorWire<'a> {
    pub message: &'a str,
}

use crate::json::JsonView;
use crate::llm::text::component::{
    CitationFormat, Collection, Content, ObjectMessage, PromptTokensDetails, ReasoningDetail,
    ReasoningDetailContent, ResponseError, ResponseMessage, ResponseUsage, Role,
};
use serde::ser::SerializeSeq;
use serde::{Serialize, Serializer};

#[derive(Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
pub(super) enum ResponseItemOutput<'a, S: AsRef<str>> {
    Message(ItemOutput<'a, S>),
    Function(FunctionOutput<'a>),
    Reasoning(ReasoningOutput<'a, S>),
}

impl<S: AsRef<str>> ResponseItemOutput<'_, S> {
    pub(super) fn with_incomplete(mut self, incomplete: bool) -> Self {
        if incomplete {
            match &mut self {
                Self::Message(item) => item.status = "incomplete",
                Self::Function(item) => item.status = "incomplete",
                Self::Reasoning(_) => {}
            }
        }
        self
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a ResponseMessage<S>> for ResponseItemOutput<'a, S> {
    type Error = crate::encoder::EncoderError;

    fn try_from(item: &'a ResponseMessage<S>) -> Result<Self, Self::Error> {
        use crate::encoder::EncoderError;
        let id = item
            .id
            .as_ref()
            .map(AsRef::as_ref)
            .filter(|id| !id.is_empty())
            .ok_or(EncoderError::InvalidInput("missing output item id"))?;
        let message = &item.message;
        let has_content = !matches!(message.content, None | Some(Content::Null));
        if message.role != Role::Assistant
            || message.tool_call_id.is_some()
            || message.reasoning.is_some()
            || message.reasoning_content.is_some()
        {
            return Err(EncoderError::Unsupported(
                "unsupported Responses API output item",
            ));
        }
        match (&message.tool_calls, &message.reasoning_details) {
            (None, None) if !has_content || item.refusal.is_none() => {
                Ok(Self::Message(ItemOutput::from((id, item))))
            }
            (Some(Collection::Single(call)), None) if !has_content && item.refusal.is_none() => {
                let call_id = call.id.as_ref();
                let name = call.function.name.as_ref();
                if call_id.is_empty() || name.is_empty() {
                    return Err(EncoderError::InvalidInput(
                        "missing function call id or name",
                    ));
                }
                Ok(Self::Function(FunctionOutput {
                    kind: "function_call",
                    id,
                    call_id,
                    name,
                    arguments: call.function.arguments.as_ref(),
                    status: if item.incomplete {
                        "incomplete"
                    } else {
                        "completed"
                    },
                }))
            }
            (None, Some(details)) if !has_content && item.refusal.is_none() && !item.incomplete => {
                let details = match details {
                    Collection::Single(detail) => std::slice::from_ref(detail),
                    Collection::Owned(details) => details.as_slice(),
                    Collection::View(_) => {
                        return Err(EncoderError::Unsupported(
                            "expected typed Responses API reasoning details",
                        ));
                    }
                };
                let mut encrypted_content = None;
                let mut count = 0;
                for detail in details {
                    if detail.format.as_ref().map(AsRef::as_ref) != Some("openai-responses-v1") {
                        return Err(EncoderError::Unsupported(
                            "incompatible Responses API reasoning format",
                        ));
                    }
                    match &detail.content {
                        ReasoningDetailContent::Summary { .. } => count += 1,
                        ReasoningDetailContent::Encrypted { data }
                            if encrypted_content.is_none() =>
                        {
                            encrypted_content = Some(data.as_ref())
                        }
                        _ => {
                            return Err(EncoderError::Unsupported(
                                "unsupported Responses API reasoning detail",
                            ));
                        }
                    }
                }
                Ok(Self::Reasoning(ReasoningOutput {
                    kind: "reasoning",
                    id,
                    summary: Summaries { details, count },
                    encrypted_content,
                }))
            }
            _ => Err(EncoderError::Unsupported(
                "mixed or unsupported Responses API output item",
            )),
        }
    }
}

#[derive(Serialize)]
pub(super) struct FunctionOutput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    call_id: &'a str,
    name: &'a str,
    arguments: &'a str,
    status: &'static str,
}

impl<'a> FunctionOutput<'a> {
    pub(super) fn started(id: &'a str, call_id: &'a str, name: &'a str) -> Self {
        Self {
            kind: "function_call",
            id,
            call_id,
            name,
            arguments: "",
            status: "in_progress",
        }
    }
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(super) struct ReasoningOutput<'a, S: AsRef<str>> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    summary: Summaries<'a, S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    encrypted_content: Option<&'a str>,
}

struct Summaries<'a, S> {
    details: &'a [ReasoningDetail<S>],
    count: usize,
}

#[derive(Serialize)]
pub(super) struct Summary<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

impl<'a> From<&'a str> for Summary<'a> {
    fn from(text: &'a str) -> Self {
        Self {
            kind: "summary_text",
            text,
        }
    }
}

impl<S: AsRef<str>> Serialize for Summaries<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let mut seq = serializer.serialize_seq(Some(self.count))?;
        for detail in self.details {
            if let ReasoningDetailContent::Summary { summary } = &detail.content {
                seq.serialize_element(&Summary {
                    kind: "summary_text",
                    text: summary.as_ref(),
                })?;
            }
        }
        seq.end()
    }
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::openai_response::response) struct ItemOutput<'a, S: AsRef<str>> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    role: &'static str,
    status: &'static str,
    content: Parts<'a, S>,
}

impl<'a, S: AsRef<str>> From<(&'a str, &'a ResponseMessage<S>)> for ItemOutput<'a, S> {
    fn from((id, message): (&'a str, &'a ResponseMessage<S>)) -> Self {
        Self {
            kind: "message",
            id,
            role: "assistant",
            status: if message.incomplete {
                "incomplete"
            } else {
                "completed"
            },
            content: Parts(message),
        }
    }
}

struct Parts<'a, S>(&'a ResponseMessage<S>);

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Part<'a> {
    OutputText {
        text: &'a str,
        annotations: Annotations<'a>,
        logprobs: Annotations<'a>,
    },
    Refusal {
        refusal: &'a str,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Annotations<'a> {
    Empty([(); 0]),
    Native(JsonView<&'a str>),
}

impl<'a> TryFrom<JsonView<&'a str>> for Annotations<'a> {
    type Error = crate::encoder::EncoderError;

    fn try_from(value: JsonView<&'a str>) -> Result<Self, Self::Error> {
        if !value
            .items()
            .is_some_and(|mut items| items.all(|item| item.as_ref().starts_with('{')))
        {
            return Err(crate::encoder::EncoderError::InvalidInput(
                "expected JSON objects in array",
            ));
        }
        Ok(Self::Native(value))
    }
}

impl<'a> Part<'a> {
    pub(super) fn text(text: &'a str) -> Self {
        Self::OutputText {
            text,
            annotations: Annotations::Empty([]),
            logprobs: Annotations::Empty([]),
        }
    }

    pub(super) fn annotated(text: &'a str, annotations: Annotations<'a>) -> Self {
        Self::OutputText {
            text,
            annotations,
            logprobs: Annotations::Empty([]),
        }
    }

    pub(super) fn scored(
        text: &'a str,
        annotations: Annotations<'a>,
        logprobs: Annotations<'a>,
    ) -> Self {
        Self::OutputText {
            text,
            annotations,
            logprobs,
        }
    }
}

impl<S: AsRef<str>> Serialize for Parts<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let content = self.0.message.content.as_ref();
        let len = match content {
            None | Some(Content::Null) => 0,
            Some(Content::TextBlocksView(_)) => {
                return Err(serde::ser::Error::custom(
                    "tool-result blocks are not response content",
                ));
            }
            Some(Content::Text(_) | Content::Object(_)) => 1,
            Some(Content::Array(values)) => values.len(),
        };
        let mut seq =
            serializer.serialize_seq(Some(len + usize::from(self.0.refusal.is_some())))?;
        let mut write = |part: &ObjectMessage<S>| {
            let value = match part {
                ObjectMessage::Text { text } => Part::text(text.as_ref()),
                ObjectMessage::AnnotatedText {
                    text,
                    citations,
                    format: CitationFormat::OpenAIResponses,
                } => Part::annotated(
                    text.as_ref(),
                    Annotations::try_from(citations.borrowed())
                        .map_err(serde::ser::Error::custom)?,
                ),
                ObjectMessage::ScoredText {
                    text,
                    citations,
                    logprobs,
                    format: CitationFormat::OpenAIResponses,
                } => {
                    let annotations = citations
                        .as_ref()
                        .map(|value| Annotations::try_from(value.borrowed()))
                        .transpose()
                        .map_err(serde::ser::Error::custom)?
                        .unwrap_or(Annotations::Empty([]));
                    let logprobs = Annotations::try_from(logprobs.borrowed())
                        .map_err(serde::ser::Error::custom)?;
                    Part::scored(text.as_ref(), annotations, logprobs)
                }
                _ => return Err(serde::ser::Error::custom("unsupported annotation format")),
            };
            seq.serialize_element(&value)
        };
        match content {
            None | Some(Content::Null) => {}
            Some(Content::TextBlocksView(_)) => {
                return Err(serde::ser::Error::custom(
                    "tool-result blocks are not response content",
                ));
            }
            Some(Content::Text(value)) => seq.serialize_element(&Part::text(value.as_ref()))?,
            Some(Content::Object(part)) => write(part)?,
            Some(Content::Array(parts)) => {
                for part in parts {
                    write(part)?;
                }
            }
        }
        if let Some(refusal) = &self.0.refusal {
            seq.serialize_element(&Part::Refusal {
                refusal: refusal.as_ref(),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::openai_response::response) struct UsageOutput<'a, S: AsRef<str>>
{
    input_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_tokens_details: Option<&'a PromptTokensDetails<S>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_tokens_details: Option<&'a JsonView<S>>,
}

impl<'a, S: AsRef<str>> From<&'a ResponseUsage<S>> for UsageOutput<'a, S> {
    fn from(value: &'a ResponseUsage<S>) -> Self {
        Self {
            input_tokens: value.prompt_tokens,
            output_tokens: value.completion_tokens,
            total_tokens: value.total_tokens,
            input_tokens_details: value.prompt_tokens_details.as_ref(),
            output_tokens_details: value.completion_tokens_details.as_ref(),
        }
    }
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::openai_response::response) struct ErrorOutput<'a> {
    pub(super) code: ErrorCode<'a>,
    pub(super) message: &'a str,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum ErrorCode<'a> {
    Native(JsonView<&'a str>),
    Fallback(&'static str),
}

impl<'a, S: AsRef<str>> From<&'a ResponseError<S>> for ErrorOutput<'a> {
    fn from(value: &'a ResponseError<S>) -> Self {
        let native = value
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.borrowed().members())
            .and_then(|mut members| {
                members.find(|(key, code)| {
                    key.as_str() == "\"code\"" && code.as_str().starts_with('"')
                })
            })
            .map(|(_, code)| code);
        Self {
            code: native.map(ErrorCode::Native).unwrap_or_else(|| {
                ErrorCode::Fallback(match value.code {
                    400 => "invalid_request_error",
                    429 => "rate_limit_exceeded",
                    _ => "server_error",
                })
            }),
            message: value.message.as_ref(),
        }
    }
}

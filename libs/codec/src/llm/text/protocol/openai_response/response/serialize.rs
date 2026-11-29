use crate::json::JsonView;
use crate::llm::text::component::{
    Content, ObjectMessage, ResponseError, ResponseMessage, ResponseUsage,
};
use serde::ser::SerializeSeq;
use serde::{Serialize, Serializer};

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
            status: "completed",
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
        annotations: [(); 0],
        logprobs: [(); 0],
    },
    Refusal {
        refusal: &'a str,
    },
}

impl<'a> Part<'a> {
    pub(super) fn text(text: &'a str) -> Self {
        Self::OutputText {
            text,
            annotations: [],
            logprobs: [],
        }
    }
}

impl<S: AsRef<str>> Serialize for Parts<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let content = self.0.message.content.as_ref();
        let len = match content {
            None | Some(Content::Null) => 0,
            Some(Content::Text(_) | Content::Object(_)) => 1,
            Some(Content::Array(values)) => values.len(),
        };
        let mut seq =
            serializer.serialize_seq(Some(len + usize::from(self.0.refusal.is_some())))?;
        let mut text = |text| {
            seq.serialize_element(&Part::OutputText {
                text,
                annotations: [],
                logprobs: [],
            })
        };
        match content {
            None | Some(Content::Null) => {}
            Some(Content::Text(value) | Content::Object(ObjectMessage::Text { text: value })) => {
                text(value.as_ref())?
            }
            Some(Content::Array(parts)) => {
                for ObjectMessage::Text { text: value } in parts {
                    text(value.as_ref())?;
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
    input_tokens_details: Option<&'a JsonView<S>>,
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

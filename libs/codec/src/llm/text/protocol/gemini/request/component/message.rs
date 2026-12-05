use super::super::super::parts::{OutputParts, Parts, ResultPart};
use super::Calls;
use crate::llm::text::component::{Content, ImageSource, Message, ObjectMessage, Role};
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum WireRole {
    #[default]
    User,
    Model,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartInput<'a> {
    #[serde(borrow)]
    text: Text<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::gemini::request) struct ContentInput<'a> {
    #[serde(default)]
    role: WireRole,
    #[serde(borrow)]
    parts: Parts<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::gemini::request) struct InstructionInput<'a> {
    #[serde(rename = "role")]
    _role: Option<WireRole>,
    #[serde(borrow)]
    parts: [PartInput<'a>; 1],
}

impl ContentInput<'_> {
    fn message(role: Role, text: &str) -> Message<&str> {
        Message {
            role,
            content: Some(Content::Text(text)),
            tool_calls: None,
            tool_call_id: None,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: None,
        }
    }
}

impl<'a> TryFrom<ContentInput<'a>> for Message<&'a str> {
    type Error = &'static str;
    fn try_from(value: ContentInput<'a>) -> Result<Self, Self::Error> {
        let role = match value.role {
            WireRole::User => Role::User,
            WireRole::Model => Role::Assistant,
        };
        (role, value.parts).try_into()
    }
}

impl<'a> ContentInput<'a> {
    pub fn result_count(&self) -> usize {
        self.parts.results.len()
    }

    pub fn project(
        mut self,
        calls: &'a mut Calls,
        result_index: usize,
    ) -> Result<Message<&'a str>, &'static str> {
        if !self.parts.results.is_empty() {
            if !matches!(self.role, WireRole::User) || self.parts.has_non_result_parts() {
                return Err("Gemini function responses require a user turn without other parts");
            }
            let result = self
                .parts
                .results
                .get(result_index)
                .ok_or("missing Gemini function result")?;
            let mut value = ContentInput::message(Role::Tool, result.response.as_str());
            value.tool_call_id = Some(calls.result(result.id, result.name)?);
            return Ok(value);
        }
        let mut start = None;
        for (call, _) in self.parts.calls.iter() {
            if call.id.is_some_and(|id| Calls::native_id(id).is_none()) {
                return Err("invalid Gemini wire call ID");
            }
            let index = calls.register(call.id, call.name)?;
            start.get_or_insert(index);
        }
        if let Some(start) = start {
            for index in 0..self.parts.calls.len() {
                self.parts
                    .calls
                    .get_mut(index)
                    .ok_or("missing Gemini call")?
                    .0
                    .id = Some(calls.id(start + index));
            }
        }
        self.try_into()
    }
}

impl<'a> From<InstructionInput<'a>> for Message<&'a str> {
    fn from(value: InstructionInput<'a>) -> Self {
        ContentInput::message(Role::System, value.parts[0].text.0)
    }
}

#[derive(Serialize)]
struct PartOutput<'a> {
    text: &'a str,
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::gemini::request) struct ContentOutput<'a, S: AsRef<str>> {
    role: WireRole,
    parts: RequestParts<'a, S>,
}

#[derive(Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
enum RequestParts<'a, S> {
    Ordinary(OutputParts<'a>),
    Multipart(MediaParts<'a, S>),
}

struct MediaParts<'a, S>(&'a [ObjectMessage<S>]);
impl<S: AsRef<str>> Serialize for MediaParts<'_, S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use serde::ser::SerializeSeq;
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Part<'a> {
            Text {
                text: &'a str,
            },
            Image {
                #[serde(rename = "inlineData")]
                inline_data: Image<'a>,
            },
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Image<'a> {
            mime_type: &'a str,
            data: &'a str,
        }
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for part in self.0 {
            let wire = match part {
                ObjectMessage::Text { text } => Part::Text {
                    text: text.as_ref(),
                },
                ObjectMessage::Image {
                    source:
                        ImageSource::Inline {
                            mime_type: Some(mime),
                            data,
                        },
                } => Part::Image {
                    inline_data: Image {
                        mime_type: mime.as_ref(),
                        data: data.as_ref(),
                    },
                },
                _ => {
                    return Err(serde::ser::Error::custom(
                        "Gemini requires inline image data with a MIME type",
                    ));
                }
            };
            seq.serialize_element(&wire)?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::llm::text::protocol::gemini::request) struct ToolResultOutput<'a> {
    function_response: ResultPart<'a>,
}

impl<'a> ToolResultOutput<'a> {
    pub fn new<S: AsRef<str>>(
        value: &'a Message<S>,
        calls: &'a Calls,
    ) -> Result<(Self, usize), &'static str> {
        let id = value
            .tool_call_id
            .as_ref()
            .ok_or("missing Gemini tool result ID")?
            .as_ref();
        let (index, name, id) = calls.resolve(id)?;
        let Some(Content::Text(text)) = &value.content else {
            return Err("missing Gemini function response");
        };
        if value.tool_calls.is_some()
            || value.reasoning.is_some()
            || value.reasoning_content.is_some()
            || value.reasoning_details.is_some()
        {
            return Err("unexpected Gemini tool result metadata");
        }
        let response = crate::json::JsonView::parse_object(text.as_ref())
            .ok_or("expected Gemini response object")?;
        Ok((
            Self {
                function_response: ResultPart { name, id, response },
            },
            index,
        ))
    }
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::gemini::request) struct InstructionOutput<'a> {
    parts: [PartOutput<'a>; 1],
}

impl InstructionOutput<'_> {
    fn parts<S: AsRef<str>>(value: &Message<S>) -> Result<[PartOutput<'_>; 1], ()> {
        if value.tool_calls.is_some()
            || value.tool_call_id.is_some()
            || value.reasoning.is_some()
            || value.reasoning_content.is_some()
            || value.reasoning_details.is_some()
        {
            return Err(());
        }
        let Some(Content::Text(text)) = &value.content else {
            return Err(());
        };
        Ok([PartOutput {
            text: text.as_ref(),
        }])
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a Message<S>> for ContentOutput<'a, S> {
    type Error = ();

    fn try_from(value: &'a Message<S>) -> Result<Self, Self::Error> {
        Ok(Self {
            role: match value.role {
                Role::User | Role::Tool => WireRole::User,
                Role::Assistant => WireRole::Model,
                _ => return Err(()),
            },
            parts: {
                if value.role == Role::User
                    && value.tool_calls.is_none()
                    && value.tool_call_id.is_none()
                    && value.reasoning.is_none()
                    && value.reasoning_content.is_none()
                    && value.reasoning_details.is_none()
                {
                    let parts = match &value.content {
                        Some(Content::Array(parts)) => Some(parts.as_slice()),
                        Some(Content::Object(part)) => Some(std::slice::from_ref(part)),
                        _ => None,
                    };
                    if let Some(parts) = parts {
                        return Ok(Self {
                            role: WireRole::User,
                            parts: RequestParts::Multipart(MediaParts(parts)),
                        });
                    }
                }
                let mut parts = OutputParts::try_from(value)?;
                parts.map_call_ids(|id| id.and_then(Calls::native_id));
                if !parts.has_parts() {
                    return Err(());
                }
                RequestParts::Ordinary(parts)
            },
        })
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a Message<S>> for InstructionOutput<'a> {
    type Error = ();

    fn try_from(value: &'a Message<S>) -> Result<Self, Self::Error> {
        if value.role != Role::System {
            return Err(());
        }
        Ok(Self {
            parts: InstructionOutput::parts(value)?,
        })
    }
}

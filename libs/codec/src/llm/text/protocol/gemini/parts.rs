use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::{
    Collection, Content, FunctionCall, Message, ReasoningDetail, ReasoningDetailContent, Role,
    ToolCall, ToolType,
};
use crate::llm::text::component::{ImageSource, ObjectMessage};
use compallm_serde_rules::borrowed::Text;
use serde::de::{Error, SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InlineData<'a> {
    #[serde(borrow)]
    pub mime_type: Text<'a>,
    #[serde(borrow)]
    pub data: Text<'a>,
}

const CALL_SIGNATURE: &str = "gemini-function-call";

pub(super) struct Items<T> {
    first: Option<T>,
    rest: Vec<T>,
}

impl<T> Default for Items<T> {
    fn default() -> Self {
        Self {
            first: None,
            rest: Vec::new(),
        }
    }
}

impl<T> Items<T> {
    pub(super) fn push(&mut self, value: T) {
        if self.first.is_none() {
            self.first = Some(value);
        } else {
            self.rest.push(value);
        }
    }
    pub(super) fn len(&self) -> usize {
        usize::from(self.first.is_some()) + self.rest.len()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.first.is_none()
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = &T> {
        self.first.iter().chain(self.rest.iter())
    }
    pub(super) fn into_iter(self) -> impl Iterator<Item = T> {
        self.first.into_iter().chain(self.rest)
    }
    pub(super) fn get(&self, index: usize) -> Option<&T> {
        if index == 0 {
            self.first.as_ref()
        } else {
            self.rest.get(index - 1)
        }
    }
    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index == 0 {
            self.first.as_mut()
        } else {
            self.rest.get_mut(index - 1)
        }
    }
    pub(super) fn collection<S>(self) -> Option<Collection<T, S>> {
        if self.rest.is_empty() {
            self.first.map(Collection::Single)
        } else {
            Some(Collection::Owned(self.into_iter().collect()))
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Items<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Read<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Read<T> {
            type Value = Items<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Items::default();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(items)
            }
        }
        de.deserialize_seq(Read(std::marker::PhantomData))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Call<'a> {
    #[serde(borrow, deserialize_with = "compallm_serde_rules::borrowed::nonempty")]
    pub(super) name: &'a str,
    #[serde(
        borrow,
        default,
        deserialize_with = "compallm_serde_rules::borrowed::optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) id: Option<&'a str>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    args: Option<JsonView<&'a str>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResultPart<'a> {
    #[serde(borrow, deserialize_with = "compallm_serde_rules::borrowed::nonempty")]
    pub(super) name: &'a str,
    #[serde(borrow)]
    pub(super) response: JsonView<&'a str>,
    #[serde(
        borrow,
        default,
        deserialize_with = "compallm_serde_rules::borrowed::optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) id: Option<&'a str>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Part<'a> {
    #[serde(borrow)]
    inline_data: Option<InlineData<'a>>,
    #[serde(borrow)]
    text: Option<Text<'a>>,
    thought: Option<bool>,
    #[serde(borrow)]
    thought_signature: Option<Text<'a>>,
    #[serde(borrow)]
    function_call: Option<Call<'a>>,
    #[serde(borrow)]
    function_response: Option<ResultPart<'a>>,
}

#[derive(Default)]
pub(super) struct Parts<'a> {
    content: Items<ObjectMessage<&'a str>>,
    thought: Option<(&'a str, Option<&'a str>)>,
    pub(super) calls: Items<(Call<'a>, Option<&'a str>)>,
    pub(super) results: Items<ResultPart<'a>>,
}

impl Parts<'_> {
    pub(super) fn is_single_text_part(&self) -> bool {
        self.content.len() == 1
            && matches!(self.content.get(0), Some(ObjectMessage::Text { .. }))
            && self.thought.is_none()
            && self.calls.is_empty()
            && self.results.is_empty()
    }

    pub(super) fn has_non_result_parts(&self) -> bool {
        !self.content.is_empty() || self.thought.is_some() || !self.calls.is_empty()
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Parts<'a> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct PartsVisitor;
        impl<'de> Visitor<'de> for PartsVisitor {
            type Value = Parts<'de>;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("supported Gemini parts")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut parts = Parts::default();
                while let Some(part) = seq.next_element::<Part<'de>>()? {
                    match (
                        part.text,
                        part.thought,
                        part.thought_signature,
                        part.function_call,
                        part.function_response,
                        part.inline_data,
                    ) {
                        (Some(Text(text)), None | Some(false), None, None, None, None) => {
                            parts.content.push(ObjectMessage::Text { text })
                        }
                        (None, None, None, None, None, Some(image))
                            if image.mime_type.0.starts_with("image/")
                                && !image.data.0.is_empty() =>
                        {
                            parts.content.push(ObjectMessage::Image {
                                source: ImageSource::Inline {
                                    mime_type: Some(image.mime_type.0),
                                    data: image.data.0,
                                },
                            });
                        }
                        (Some(Text(text)), Some(true), signature, None, None, None)
                            if parts.thought.is_none() =>
                        {
                            parts.thought = Some((text, signature.map(|v| v.0)))
                        }
                        (None, None, signature, Some(call), None, None) => {
                            parts.calls.push((call, signature.map(|text| text.0)))
                        }
                        (None, None, None, None, Some(result), None) => parts.results.push(result),
                        _ => return Err(A::Error::custom("unsupported Gemini part combination")),
                    }
                }
                if parts.content.is_empty()
                    && parts.thought.is_none()
                    && parts.calls.is_empty()
                    && parts.results.is_empty()
                {
                    return Err(A::Error::custom("empty Gemini parts"));
                }
                Ok(parts)
            }
        }
        de.deserialize_seq(PartsVisitor)
    }
}

impl<'a> TryFrom<(Role, Parts<'a>)> for Message<&'a str> {
    type Error = &'static str;
    fn try_from((role, parts): (Role, Parts<'a>)) -> Result<Self, Self::Error> {
        if role != Role::Assistant && (!parts.calls.is_empty() || parts.thought.is_some()) {
            return Err("Gemini model parts require the model role");
        }
        let (role, content, tool_call_id) = if let Some(result) = parts.results.get(0) {
            if role != Role::User || !parts.content.is_empty() || parts.results.len() != 1 {
                return Err("Gemini function response requires a standalone user message");
            }
            (
                Role::Tool,
                Some(Content::Text(result.response.as_str())),
                Some(result.id.unwrap_or(result.name)),
            )
        } else {
            (
                role,
                match parts.content.collection::<&str>() {
                    None => None,
                    Some(Collection::Single(ObjectMessage::Text { text })) => {
                        Some(Content::Text(text))
                    }
                    Some(Collection::Single(part)) => Some(Content::Object(part)),
                    Some(Collection::Owned(parts)) => Some(Content::Array(parts)),
                    Some(Collection::View(_)) => unreachable!(),
                },
                None,
            )
        };
        let mut reasoning = Items::default();
        if let Some((text, signature)) = parts.thought {
            reasoning.push(ReasoningDetail {
                content: ReasoningDetailContent::Text { text, signature },
                id: None,
                index: None,
                format: Some("gemini"),
            });
        }
        let mut calls = Items::default();
        for (index, (call, signature)) in parts.calls.into_iter().enumerate() {
            if let Some(data) = signature {
                reasoning.push(ReasoningDetail {
                    content: ReasoningDetailContent::Encrypted { data },
                    id: call.id,
                    index: Some(u32::try_from(index).map_err(|_| "too many Gemini calls")?),
                    format: Some(CALL_SIGNATURE),
                });
            }
            calls.push(ToolCall {
                id: call.id.unwrap_or(""),
                kind: ToolType::Function,
                function: FunctionCall {
                    name: call.name,
                    arguments: call
                        .args
                        .map_or(JsonArgument::Text(""), JsonArgument::Value),
                },
            });
        }
        Ok(Self {
            role,
            content,
            tool_call_id,
            tool_calls: calls.collection(),
            reasoning: None,
            reasoning_content: None,
            reasoning_details: reasoning.collection(),
        })
    }
}

#[derive(Default)]
pub(super) struct OutputParts<'a> {
    text: Option<&'a str>,
    thought: Option<(&'a str, Option<&'a str>)>,
    calls: Items<(Call<'a>, Option<&'a str>)>,
    result: Option<ResultPart<'a>>,
}

impl Serialize for OutputParts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct TextPart<'a> {
            text: &'a str,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Thought<'a> {
            text: &'a str,
            thought: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            thought_signature: Option<&'a str>,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct FunctionCallPart<'a> {
            function_call: &'a Call<'a>,
            #[serde(skip_serializing_if = "Option::is_none")]
            thought_signature: Option<&'a str>,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct FunctionResponsePart<'a> {
            function_response: &'a ResultPart<'a>,
        }
        let mut seq = serializer.serialize_seq(None)?;
        if let Some((text, thought_signature)) = self.thought {
            seq.serialize_element(&Thought {
                text,
                thought: true,
                thought_signature,
            })?;
        }
        if let Some(text) = self.text {
            seq.serialize_element(&TextPart { text })?;
        }
        for (function_call, thought_signature) in self.calls.iter() {
            seq.serialize_element(&FunctionCallPart {
                function_call,
                thought_signature: *thought_signature,
            })?;
        }
        if let Some(function_response) = &self.result {
            seq.serialize_element(&FunctionResponsePart { function_response })?;
        }
        seq.end()
    }
}

impl<'a> OutputParts<'a> {
    pub(super) fn map_call_ids(&mut self, map: impl Fn(Option<&'a str>) -> Option<&'a str>) {
        for index in 0..self.calls.len() {
            if let Some((call, _)) = self.calls.get_mut(index) {
                call.id = map(call.id);
            }
        }
    }
    pub(super) fn has_parts(&self) -> bool {
        self.text.is_some()
            || self.thought.is_some()
            || !self.calls.is_empty()
            || self.result.is_some()
    }

    pub(super) fn model<S: AsRef<str>>(
        content: &'a Option<Content<S>>,
        reasoning: Option<&'a Collection<ReasoningDetail<S>, S>>,
        calls: Items<(&'a str, Option<&'a str>, Option<&'a str>)>,
    ) -> Result<Self, ()> {
        let text = match content {
            Some(Content::Text(text)) => Some(text.as_ref()),
            None => None,
            _ => return Err(()),
        };
        Self::model_calls(text, reasoning, calls)
    }

    fn model_calls<S: AsRef<str>>(
        text: Option<&'a str>,
        reasoning: Option<&'a Collection<ReasoningDetail<S>, S>>,
        descriptors: Items<(&'a str, Option<&'a str>, Option<&'a str>)>,
    ) -> Result<Self, ()> {
        let mut calls = Items::default();
        for (name, id, args) in descriptors.into_iter() {
            if name.is_empty() {
                return Err(());
            }
            calls.push((
                Call {
                    name,
                    id,
                    args: args.map(object).transpose()?,
                },
                None,
            ));
        }
        let details = match reasoning {
            None => &[][..],
            Some(Collection::Single(detail)) => std::slice::from_ref(detail),
            Some(Collection::Owned(details)) => details,
            Some(Collection::View(_)) => return Err(()),
        };
        let mut thought = None;
        for detail in details {
            if detail
                .format
                .as_ref()
                .is_some_and(|format| format.as_ref() == CALL_SIGNATURE)
            {
                let index = detail.index.ok_or(())? as usize;
                let (call, signature) = calls.get_mut(index).ok_or(())?;
                if signature.is_some() || detail.id.as_ref().map(AsRef::as_ref) != call.id {
                    return Err(());
                }
                let ReasoningDetailContent::Encrypted { data } = &detail.content else {
                    return Err(());
                };
                if data.as_ref().is_empty() {
                    return Err(());
                }
                *signature = Some(data.as_ref());
            } else {
                if thought.is_some()
                    || detail.id.is_some()
                    || detail.index.is_some()
                    || detail
                        .format
                        .as_ref()
                        .is_some_and(|format| format.as_ref() != "gemini")
                {
                    return Err(());
                }
                let ReasoningDetailContent::Text { text, signature } = &detail.content else {
                    return Err(());
                };
                thought = Some((text.as_ref(), signature.as_ref().map(AsRef::as_ref)));
            }
        }
        Ok(Self {
            text,
            thought,
            calls,
            result: None,
        })
    }
}

fn object(source: &str) -> Result<JsonView<&str>, ()> {
    JsonView::parse_object(source).ok_or(())
}

impl<'a, S: AsRef<str>> TryFrom<&'a Message<S>> for OutputParts<'a> {
    type Error = ();
    fn try_from(value: &'a Message<S>) -> Result<Self, Self::Error> {
        if value.reasoning.is_some() || value.reasoning_content.is_some() {
            return Err(());
        }
        if value.role == Role::Tool {
            let name = value
                .tool_call_id
                .as_ref()
                .map(AsRef::as_ref)
                .filter(|v| !v.is_empty())
                .ok_or(())?;
            let Some(Content::Text(response)) = &value.content else {
                return Err(());
            };
            if value.tool_calls.is_some() || value.reasoning_details.is_some() {
                return Err(());
            }
            return Ok(Self {
                result: Some(ResultPart {
                    name,
                    id: None,
                    response: object(response.as_ref())?,
                }),
                ..Default::default()
            });
        }
        if value.tool_call_id.is_some()
            || (value.role != Role::Assistant
                && (value.tool_calls.is_some() || value.reasoning_details.is_some()))
        {
            return Err(());
        }
        let calls = match &value.tool_calls {
            None => &[][..],
            Some(Collection::Single(call)) => std::slice::from_ref(call),
            Some(Collection::Owned(calls)) => calls,
            Some(Collection::View(_)) => return Err(()),
        };
        let mut descriptors = Items::default();
        for call in calls {
            let id = call.id.as_ref();
            let args = call.function.arguments.as_ref();
            descriptors.push((
                call.function.name.as_ref(),
                (!id.is_empty()).then_some(id),
                (!args.is_empty()).then_some(args),
            ));
        }
        let text = match &value.content {
            Some(Content::Text(text)) => Some(text.as_ref()),
            None => None,
            _ => return Err(()),
        };
        Self::model_calls(text, value.reasoning_details.as_ref(), descriptors)
    }
}

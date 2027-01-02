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

pub(in crate::llm::text) const CALL_SIGNATURE: &str = "gemini-function-call";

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
    args: Option<CallArguments<'a>>,
}

enum CallArguments<'a> {
    View(JsonView<&'a str>),
    Decoded(String),
}

impl<'de: 'a, 'a> Deserialize<'de> for CallArguments<'a> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        JsonView::deserialize(de).map(Self::View)
    }
}

impl Serialize for CallArguments<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::View(view) => view.serialize(serializer),
            Self::Decoded(text) => CallArguments::object(text)
                .map_err(|()| serde::ser::Error::custom("invalid tool arguments"))?
                .serialize(serializer),
        }
    }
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

/// A part of a model response, which can carry fields and kinds this codec does not know.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResponsePart<'a> {
    #[serde(borrow)]
    inline_data: Option<InlineData<'a>>,
    #[serde(borrow)]
    text: Option<Text<'a>>,
    thought: Option<bool>,
    #[serde(borrow)]
    thought_signature: Option<Text<'a>>,
    #[serde(borrow)]
    function_call: Option<Call<'a>>,
}

impl<'a> ResponsePart<'a> {
    /// Returns `None` for parts that carry nothing for the client, such as the code that
    /// Gemini ran or the signature of plain text.
    fn into_part(self) -> Option<Part<'a>> {
        let thought = self.thought.filter(|&thought| thought);
        let text = self.text.filter(|Text(text)| {
            thought.is_some() || !text.is_empty() || self.thought_signature.is_none()
        });
        if text.is_none() && self.function_call.is_none() && self.inline_data.is_none() {
            return None;
        }
        Some(Part {
            thought_signature: self
                .thought_signature
                .filter(|_| thought.is_some() || self.function_call.is_some()),
            thought,
            text,
            function_call: self.function_call,
            inline_data: self.inline_data,
            function_response: None,
        })
    }
}

#[derive(Default)]
pub(super) struct Parts<'a, const TRACK_INDICES: bool = false> {
    content: Items<ObjectMessage<&'a str>>,
    content_indices: Vec<usize>,
    thoughts: Items<(&'a str, Option<&'a str>)>,
    pub(super) calls: Items<(Call<'a>, Option<&'a str>)>,
    pub(super) results: Items<ResultPart<'a>>,
}

impl<'a, const TRACK_INDICES: bool> Parts<'a, TRACK_INDICES> {
    pub(super) fn take_content_indices(&mut self) -> Vec<usize> {
        if self.content_indices.is_empty()
            && (!self.calls.is_empty() || !self.thoughts.is_empty())
            && !self.content.is_empty()
        {
            self.content_indices.extend(0..self.content.len());
        }
        std::mem::take(&mut self.content_indices)
    }

    fn push_content(&mut self, index: usize, content: ObjectMessage<&'a str>) {
        let len = self.content.len();
        if TRACK_INDICES && index != len && self.content_indices.is_empty() {
            self.content_indices.extend(0..len);
        }
        if TRACK_INDICES && (index != len || !self.content_indices.is_empty()) {
            self.content_indices.push(index);
        }
        self.content.push(content);
    }

    pub(super) fn has_non_result_parts(&self) -> bool {
        !self.content.is_empty() || !self.thoughts.is_empty() || !self.calls.is_empty()
    }
}

impl<'de: 'a, 'a, const TRACK_INDICES: bool> Deserialize<'de> for Parts<'a, TRACK_INDICES> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct PartsVisitor<const TRACK_INDICES: bool>;
        impl<'de, const TRACK_INDICES: bool> Visitor<'de> for PartsVisitor<TRACK_INDICES> {
            type Value = Parts<'de, TRACK_INDICES>;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("supported Gemini parts")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut parts = Parts::default();
                let mut index = 0;
                loop {
                    let part = if TRACK_INDICES {
                        let Some(part) = seq.next_element::<ResponsePart<'de>>()? else {
                            break;
                        };
                        let Some(part) = part.into_part() else {
                            index += 1;
                            continue;
                        };
                        part
                    } else {
                        let Some(part) = seq.next_element::<Part<'de>>()? else {
                            break;
                        };
                        part
                    };
                    match (
                        part.text,
                        part.thought,
                        part.thought_signature,
                        part.function_call,
                        part.function_response,
                        part.inline_data,
                    ) {
                        (Some(Text(text)), None | Some(false), None, None, None, None) => {
                            parts.push_content(index, ObjectMessage::Text { text })
                        }
                        (None, None, None, None, None, Some(image))
                            if image.mime_type.0.starts_with("image/")
                                && !image.data.0.is_empty() =>
                        {
                            parts.push_content(
                                index,
                                ObjectMessage::Image {
                                    source: ImageSource::Inline {
                                        mime_type: Some(image.mime_type.0),
                                        data: image.data.0,
                                    },
                                },
                            );
                        }
                        (Some(Text(text)), Some(true), signature, None, None, None)
                            if TRACK_INDICES || parts.thoughts.is_empty() =>
                        {
                            parts.thoughts.push((text, signature.map(|v| v.0)))
                        }
                        (None, None, signature, Some(call), None, None) => {
                            parts.calls.push((call, signature.map(|text| text.0)))
                        }
                        (None, None, None, None, Some(result), None) => parts.results.push(result),
                        _ => return Err(A::Error::custom("unsupported Gemini part combination")),
                    }
                    index += 1;
                }
                if !TRACK_INDICES
                    && parts.content.is_empty()
                    && parts.thoughts.is_empty()
                    && parts.calls.is_empty()
                    && parts.results.is_empty()
                {
                    return Err(A::Error::custom("empty Gemini parts"));
                }
                Ok(parts)
            }
        }
        de.deserialize_seq(PartsVisitor::<TRACK_INDICES>)
    }
}

impl<'a, const TRACK_INDICES: bool> TryFrom<(Role, Parts<'a, TRACK_INDICES>)> for Message<&'a str> {
    type Error = &'static str;
    fn try_from((role, parts): (Role, Parts<'a, TRACK_INDICES>)) -> Result<Self, Self::Error> {
        if role != Role::Assistant && (!parts.calls.is_empty() || !parts.thoughts.is_empty()) {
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
        for (text, signature) in parts.thoughts.into_iter() {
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
                    arguments: call.args.map_or(JsonArgument::Text(""), |args| match args {
                        CallArguments::View(view) => JsonArgument::Value(view),
                        CallArguments::Decoded(_) => {
                            unreachable!("Gemini input uses borrowed JSON")
                        }
                    }),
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
    texts: Items<&'a str>,
    thoughts: Items<(&'a str, Option<&'a str>)>,
    calls: Items<(Call<'a>, Option<&'a str>)>,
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
        let mut seq = serializer.serialize_seq(None)?;
        for &(text, thought_signature) in self.thoughts.iter() {
            seq.serialize_element(&Thought {
                text,
                thought: true,
                thought_signature,
            })?;
        }
        for &text in self.texts.iter() {
            seq.serialize_element(&TextPart { text })?;
        }
        for (function_call, thought_signature) in self.calls.iter() {
            seq.serialize_element(&FunctionCallPart {
                function_call,
                thought_signature: *thought_signature,
            })?;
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
        !self.texts.is_empty() || !self.thoughts.is_empty() || !self.calls.is_empty()
    }

    fn model<S: AsRef<str>>(
        content: &'a Option<Content<S>>,
        reasoning: Option<&'a Collection<ReasoningDetail<S>, S>>,
        calls: Items<(&'a str, Option<&'a str>, Option<&'a str>)>,
    ) -> Result<Self, ()> {
        let mut texts = Items::default();
        match content {
            Some(Content::Text(text)) => texts.push(text.as_ref()),
            Some(Content::Array(parts)) => {
                for part in parts {
                    let ObjectMessage::Text { text } = part else {
                        return Err(());
                    };
                    texts.push(text.as_ref());
                }
            }
            None | Some(Content::Null) => {}
            _ => return Err(()),
        }
        Self::model_calls(texts, reasoning, calls)
    }

    fn model_calls<S: AsRef<str>>(
        texts: Items<&'a str>,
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
                    args: args
                        .map(|args| {
                            if args.starts_with('"') {
                                let decoded: String = serde_json::from_str(args).map_err(|_| ())?;
                                CallArguments::object(&decoded)?;
                                Ok(CallArguments::Decoded(decoded))
                            } else {
                                CallArguments::object(args).map(CallArguments::View)
                            }
                        })
                        .transpose()?,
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
        let mut thoughts = Items::default();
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
                if detail.id.is_some()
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
                thoughts.push((text.as_ref(), signature.as_ref().map(AsRef::as_ref)));
            }
        }
        Ok(Self {
            texts,
            thoughts,
            calls,
        })
    }
}

impl CallArguments<'_> {
    fn object(source: &str) -> Result<JsonView<&str>, ()> {
        JsonView::parse_object(source).ok_or(())
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a Message<S>> for OutputParts<'a> {
    type Error = ();
    fn try_from(value: &'a Message<S>) -> Result<Self, Self::Error> {
        if value.reasoning.is_some() || value.reasoning_content.is_some() {
            return Err(());
        }
        // Tool results are function responses, not parts. The request encoder
        // resolves them against the recorded calls instead.
        if value.role == Role::Tool {
            return Err(());
        }
        if value.tool_call_id.is_some()
            || (value.role != Role::Assistant
                && (value.tool_calls.is_some() || value.reasoning_details.is_some()))
        {
            return Err(());
        }
        let mut descriptors = Items::default();
        match &value.tool_calls {
            None => {}
            Some(Collection::Single(call)) => descriptors.push(Call::call_descriptor(call)),
            Some(Collection::Owned(calls)) => {
                for call in calls {
                    descriptors.push(Call::call_descriptor(call));
                }
            }
            Some(Collection::View(view)) => {
                let view = view.borrowed();
                for call in view.items().ok_or(())? {
                    descriptors.push(Call::borrowed_call(view.projection(), call)?);
                }
            }
        }
        Self::model(
            &value.content,
            value.reasoning_details.as_ref(),
            descriptors,
        )
    }
}

impl Call<'_> {
    pub(super) fn call_descriptor<S: AsRef<str>>(
        call: &ToolCall<S>,
    ) -> (&str, Option<&str>, Option<&str>) {
        let id = call.id.as_ref();
        let args = call.function.arguments.as_ref();
        (
            call.function.name.as_ref(),
            (!id.is_empty()).then_some(id),
            (!args.is_empty()).then_some(args),
        )
    }

    pub(super) fn borrowed_call(
        projection: crate::json::ArrayProjection,
        call: JsonView<&str>,
    ) -> Result<(&str, Option<&str>, Option<&str>), ()> {
        let native = projection == crate::json::ArrayProjection::ToolUse;
        let function = if native {
            call
        } else {
            call.member("function").ok_or(())?
        };
        let name = Call::borrowed_wire_text(function.member("name").ok_or(())?)?;
        let id = call
            .member("id")
            .map(Call::borrowed_wire_text)
            .transpose()?;
        let args = function.member(if native { "input" } else { "arguments" });
        let args = args.map(|value| value.as_str());
        Ok((name, id, args))
    }

    fn borrowed_wire_text(value: JsonView<&str>) -> Result<&str, ()> {
        serde_json::from_str(value.as_str()).map_err(|_| ())
    }
}

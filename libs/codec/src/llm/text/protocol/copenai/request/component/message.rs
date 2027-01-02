use super::CollectionWire;
use super::tools::ToolTypeWire;
use crate::llm::text::component::*;
use compallm_serde_rules::borrowed;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_with::{SerializeAs, serde_as};

#[serde_as]
#[derive(Serialize)]
#[serde(remote = "Message", deny_unknown_fields)]
pub(in crate::llm::text::protocol::copenai) struct MessageWire<T: Serialize + AsRef<str>> {
    #[serde(with = "RoleWire")]
    role: Role,
    #[serde(
        default,
        serialize_with = "serde_with::As::<Option<ContentWire<T>>>::serialize",
        skip_serializing_if = "Option::is_none"
    )]
    content: Option<Content<T>>,
    #[serde_as(as = "Option<CollectionWire<ToolCallWire<T>>>")]
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Collection<ToolCall<T>, T>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_content: Option<T>,
    #[serde_as(as = "Option<CollectionWire<ReasoningWire<T>>>")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_details: Option<Collection<ReasoningDetail<T>, T>>,
}

impl<S: Serialize + AsRef<str>> MessageWire<S> {
    pub(in crate::llm::text::protocol::copenai) fn serialize_response<T: Serializer>(
        message: &Message<S>,
        serializer: T,
    ) -> Result<T::Ok, T::Error> {
        use crate::llm::text::protocol::copenai::response::content::ChatText;
        use serde::ser::SerializeMap;
        use serde_with::ser::SerializeAsWrap;

        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry(
            "role",
            &SerializeAsWrap::<_, RoleOutput>::new(&message.role),
        )?;
        if let Some(content) = &message.content {
            map.serialize_entry("content", &ChatText(content))?;
        }
        if let Some(calls) = &message.tool_calls {
            map.serialize_entry(
                "tool_calls",
                &SerializeAsWrap::<_, CollectionWire<ToolCallWire<S>>>::new(calls),
            )?;
        }
        if let Some(reasoning) = &message.reasoning {
            map.serialize_entry("reasoning", reasoning)?;
        }
        if let Some(reasoning) = &message.reasoning_content {
            map.serialize_entry("reasoning_content", reasoning)?;
        }
        if let Some(details) = &message.reasoning_details {
            map.serialize_entry(
                "reasoning_details",
                &SerializeAsWrap::<_, CollectionWire<ReasoningWire<S>>>::new(details),
            )?;
        }
        map.end()
    }

    pub(super) fn serialize_request<T: Serializer>(
        message: &Message<S>,
        serializer: T,
    ) -> Result<T::Ok, T::Error> {
        Message::serialize_chat_request_message(message, serializer, Self::serialize)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Role", rename_all = "snake_case")]
pub(in crate::llm::text::protocol::copenai::request) enum RoleWire {
    System,
    Developer,
    User,
    Assistant,
    Tool,
}

struct RoleOutput;

impl SerializeAs<Role> for RoleOutput {
    fn serialize_as<T: Serializer>(role: &Role, serializer: T) -> Result<T::Ok, T::Error> {
        RoleWire::serialize(role, serializer)
    }
}

#[serde_as]
#[derive(Serialize)]
#[serde(remote = "Content", untagged)]
pub(super) enum ContentWire<T: Serialize + AsRef<str>> {
    Null,
    Text(T),
    Object(#[serde_as(as = "ObjectMessageWire<T>")] ObjectMessage<T>),
    Array(#[serde_as(as = "Vec<ObjectMessageWire<T>>")] Vec<ObjectMessage<T>>),
    TextBlocksView(crate::json::JsonView<T>),
}

impl<T: Serialize + AsRef<str>> SerializeAs<Content<T>> for ContentWire<T> {
    fn serialize_as<S: Serializer>(value: &Content<T>, serializer: S) -> Result<S::Ok, S::Error> {
        if let Content::TextBlocksView(view) = value {
            return crate::llm::text::request::TextBlocks(view.borrowed()).serialize(serializer);
        }
        Self::serialize(value, serializer)
    }
}

struct ObjectMessageWire<T>(std::marker::PhantomData<T>);

impl<T: AsRef<str>> SerializeAs<ObjectMessage<T>> for ObjectMessageWire<T> {
    fn serialize_as<S: Serializer>(
        value: &ObjectMessage<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut part = serializer.serialize_struct("Part", 2)?;
        match value {
            ObjectMessage::Text { text } => {
                part.serialize_field("type", "text")?;
                part.serialize_field("text", text.as_ref())?;
            }
            ObjectMessage::Image { source } => {
                #[derive(Serialize)]
                struct Image<U> {
                    url: U,
                }
                part.serialize_field("type", "image_url")?;
                part.serialize_field(
                    "image_url",
                    &Image {
                        url: crate::llm::text::component::image::ImageUrl(source),
                    },
                )?;
            }
            ObjectMessage::File { source, name } => {
                part.serialize_field("type", "file")?;
                part.serialize_field(
                    "file",
                    &crate::llm::text::request::image::ChatFile::new(source, name.as_ref()),
                )?;
            }
            ObjectMessage::Audio { format, data } => {
                #[derive(Serialize)]
                struct Audio<'a> {
                    data: &'a str,
                    format: &'a str,
                }
                part.serialize_field("type", "input_audio")?;
                part.serialize_field(
                    "input_audio",
                    &Audio {
                        data: data.as_ref(),
                        format: format.as_ref(),
                    },
                )?;
            }
            _ => return Err(serde::ser::Error::custom("unsupported chat content part")),
        }
        part.end()
    }
}

#[derive(Serialize)]
#[serde(remote = "ToolCall", deny_unknown_fields)]
pub(in crate::llm::text::protocol::copenai) struct ToolCallWire<T: Serialize + AsRef<str>> {
    id: T,
    #[serde(rename = "type", with = "ToolTypeWire")]
    kind: ToolType,
    #[serde(with = "FunctionCallWire")]
    function: FunctionCall<T>,
}

impl<T: Serialize + AsRef<str>> SerializeAs<ToolCall<T>> for ToolCallWire<T> {
    fn serialize_as<S: Serializer>(value: &ToolCall<T>, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(value, serializer)
    }
}

#[derive(Serialize)]
#[serde(remote = "FunctionCall", deny_unknown_fields)]
struct FunctionCallWire<T: Serialize + AsRef<str>> {
    name: T,
    arguments: crate::json::JsonArgument<T>,
}

#[derive(Serialize)]
#[serde(remote = "ReasoningDetail")]
pub(in crate::llm::text::protocol::copenai) struct ReasoningWire<T: Serialize> {
    #[serde(flatten, with = "ReasoningContentWire")]
    content: ReasoningDetailContent<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<u32>,
}

#[derive(Serialize)]
#[serde(remote = "ReasoningDetailContent", tag = "type")]
enum ReasoningContentWire<T: Serialize> {
    #[serde(rename = "reasoning.summary")]
    Summary { summary: T },
    #[serde(rename = "reasoning.text")]
    Text {
        text: T,
        #[serde(skip_serializing_if = "Option::is_none")]
        signature: Option<T>,
    },
    #[serde(rename = "reasoning.encrypted")]
    Encrypted { data: T },
}

impl<T: Serialize> SerializeAs<ReasoningDetail<T>> for ReasoningWire<T> {
    fn serialize_as<S: Serializer>(
        value: &ReasoningDetail<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        Self::serialize(value, serializer)
    }
}

#[serde_as]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::copenai::request) struct MessageInput<'a> {
    #[serde(with = "RoleWire")]
    role: Role,
    #[serde(default, borrow, deserialize_with = "ContentVisitor::deserialize")]
    content: Option<Content<&'a str>>,
    #[serde(default, borrow)]
    #[serde_as(as = "Option<CollectionWire<serde_with::FromInto<ToolCallInput<'a>>>>")]
    tool_calls: Option<Collection<ToolCall<&'a str>, &'a str>>,
    #[serde(default, borrow, deserialize_with = "borrowed::optional_text")]
    tool_call_id: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::optional_text")]
    reasoning: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::optional_text")]
    reasoning_content: Option<&'a str>,
    #[serde(default, borrow)]
    #[serde_as(as = "Option<CollectionWire<serde_with::TryFromInto<ReasoningInput<'a>>>>")]
    reasoning_details: Option<Collection<ReasoningDetail<&'a str>, &'a str>>,
}

impl<'a> TryFrom<MessageInput<'a>> for Message<&'a str> {
    type Error = &'static str;
    fn try_from(value: MessageInput<'a>) -> Result<Self, Self::Error> {
        let value = Self {
            role: value.role,
            content: value.content,
            tool_calls: value.tool_calls,
            tool_call_id: value.tool_call_id,
            reasoning: value.reasoning,
            reasoning_content: value.reasoning_content,
            reasoning_details: value.reasoning_details,
        };
        let history = value.tool_calls.as_ref().is_some_and(|v| !v.is_empty())
            || value.reasoning.is_some()
            || value.reasoning_content.is_some()
            || value
                .reasoning_details
                .as_ref()
                .is_some_and(|v| !v.is_empty());
        let has_content = value
            .content
            .as_ref()
            .is_some_and(|v| !matches!(v, Content::Null));
        if (value.role != Role::Assistant
            && (value.tool_calls.is_some()
                || value.reasoning.is_some()
                || value.reasoning_content.is_some()
                || value.reasoning_details.is_some()))
            || (value.role == Role::Tool
                && (value.tool_call_id.as_ref().is_none_or(|v| v.is_empty())
                    || !matches!(
                        value.content,
                        Some(
                            Content::Text(_)
                                | Content::TextBlocksView(_)
                                | Content::Array(_)
                                | Content::Object(_)
                        )
                    )))
            || (value.role != Role::Tool && value.tool_call_id.is_some())
            || (!has_content && !(value.role == Role::Assistant && history))
        {
            return Err("invalid request message");
        }
        Ok(value)
    }
}

impl ContentVisitor {
    pub(in crate::llm::text::protocol) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Content<&'de str>>, D::Error> {
        deserializer
            .deserialize_newtype_struct("codec::json::collection_or_value", ContentVisitor)
            .map(Some)
    }
}
pub(in crate::llm::text::protocol) struct ContentVisitor;
impl<'de> serde::de::Visitor<'de> for ContentVisitor {
    type Value = Content<&'de str>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("null, text, a text object, or an array of text objects")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(Content::Null)
    }
    fn visit_borrowed_str<E: serde::de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(Content::Text(v))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        use serde::de::Error;
        ChatPart::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            .and_then(|part| part.try_into().map_err(A::Error::custom))
            .map(Content::Object)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        use serde::de::Error;
        struct ReadParts(bool);
        impl<'de> serde::de::DeserializeSeed<'de> for ReadParts {
            type Value = Vec<ObjectMessage<&'de str>>;
            fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
                struct Parts(bool);
                impl<'de> serde::de::Visitor<'de> for Parts {
                    type Value = Vec<ObjectMessage<&'de str>>;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("chat content parts")
                    }
                    fn visit_seq<A: serde::de::SeqAccess<'de>>(
                        self,
                        mut seq: A,
                    ) -> Result<Self::Value, A::Error> {
                        let mut parts = Vec::new();
                        while let Some(part) = seq.next_element::<ChatPart<'de>>()? {
                            let part = ObjectMessage::try_from(part).map_err(A::Error::custom)?;
                            if self.0 {
                                parts.push(part);
                            }
                        }
                        Ok(parts)
                    }
                }
                de.deserialize_seq(Parts(self.0))
            }
        }
        let source = seq
            .next_element::<&'de str>()?
            .ok_or_else(|| A::Error::custom("missing content source"))?;
        let view = crate::json::JsonView::from_validated(source);
        let has_images = view.items().into_iter().flatten().any(|part| {
            part.members().into_iter().flatten().any(|(key, _)| {
                key.decode_string(&mut [0; 9])
                    .is_ok_and(|key| key == "image_url")
            })
        });
        let parts = seq
            .next_element_seed(ReadParts(has_images))?
            .ok_or_else(|| A::Error::custom("missing content parts"))?;
        Ok(if has_images {
            Content::Array(parts)
        } else {
            Content::TextBlocksView(view)
        })
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatPart<'a> {
    #[serde(rename = "type")]
    kind: PartKind,
    #[serde(borrow)]
    text: Option<borrowed::Text<'a>>,
    #[serde(borrow)]
    image_url: Option<crate::llm::text::component::image::ChatImage<'a>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PartKind {
    Text,
    ImageUrl,
}
impl<'a> TryFrom<ChatPart<'a>> for ObjectMessage<&'a str> {
    type Error = &'static str;
    fn try_from(part: ChatPart<'a>) -> Result<Self, Self::Error> {
        match (part.kind, part.text, part.image_url) {
            (PartKind::Text, Some(text), None) => Ok(Self::Text { text: text.0 }),
            (PartKind::ImageUrl, None, Some(image)) => Ok(Self::Image {
                source: image.try_into()?,
            }),
            _ => Err("invalid chat content part"),
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::copenai) struct ToolCallInput<'a> {
    #[serde(borrow, deserialize_with = "borrowed::nonempty")]
    id: &'a str,
    #[serde(rename = "type", with = "ToolTypeWire")]
    kind: ToolType,
    #[serde(borrow)]
    function: FunctionCallInput<'a>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FunctionCallInput<'a> {
    #[serde(borrow, deserialize_with = "borrowed::nonempty")]
    name: &'a str,
    #[serde(borrow)]
    arguments: crate::json::JsonArgument<&'a str>,
}
impl<'a> From<ToolCallInput<'a>> for ToolCall<&'a str> {
    fn from(v: ToolCallInput<'a>) -> Self {
        Self {
            id: v.id,
            kind: v.kind,
            function: FunctionCall {
                name: v.function.name,
                arguments: v.function.arguments,
            },
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::copenai) struct ReasoningInput<'a> {
    #[serde(rename = "type")]
    kind: ReasoningKind,
    #[serde(
        default,
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::present_text"
    )]
    summary: Option<&'a str>,
    #[serde(
        default,
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::present_text"
    )]
    text: Option<&'a str>,
    #[serde(
        default,
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::present_text"
    )]
    data: Option<&'a str>,
    #[serde(
        default,
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::present_optional_text"
    )]
    signature: Option<Option<&'a str>>,
    #[serde(default, borrow, deserialize_with = "borrowed::optional_text")]
    id: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::optional_text")]
    format: Option<&'a str>,
    index: Option<u32>,
}

#[derive(Deserialize)]
enum ReasoningKind {
    #[serde(rename = "reasoning.summary", alias = "summary")]
    Summary,
    #[serde(rename = "reasoning.text", alias = "text")]
    Text,
    #[serde(rename = "reasoning.encrypted", alias = "encrypted")]
    Encrypted,
}
impl<'a> TryFrom<ReasoningInput<'a>> for ReasoningDetail<&'a str> {
    type Error = &'static str;
    fn try_from(v: ReasoningInput<'a>) -> Result<Self, Self::Error> {
        let content = match v.kind {
            ReasoningKind::Summary
                if v.text.is_none() && v.data.is_none() && v.signature.is_none() =>
            {
                ReasoningDetailContent::Summary {
                    summary: v.summary.ok_or("missing summary")?,
                }
            }
            ReasoningKind::Text if v.summary.is_none() && v.data.is_none() => {
                ReasoningDetailContent::Text {
                    text: v.text.ok_or("missing text")?,
                    signature: v.signature.flatten(),
                }
            }
            ReasoningKind::Encrypted
                if v.summary.is_none() && v.text.is_none() && v.signature.is_none() =>
            {
                ReasoningDetailContent::Encrypted {
                    data: v.data.ok_or("missing data")?,
                }
            }
            _ => return Err("invalid reasoning detail"),
        };
        Ok(Self {
            content,
            id: v.id,
            format: v.format,
            index: v.index,
        })
    }
}

impl Message<()> {
    pub(in crate::llm::text::protocol) fn serialize_chat_request_message<S, T>(
        message: &Message<S>,
        serializer: T,
        serialize_message: impl FnOnce(&Message<S>, T) -> Result<T::Ok, T::Error>,
    ) -> Result<T::Ok, T::Error>
    where
        S: AsRef<str>,
        T: Serializer,
    {
        let parts = match &message.content {
            Some(Content::Array(parts)) => parts.as_slice(),
            Some(Content::Object(part)) => std::slice::from_ref(part),
            _ => &[],
        };
        if message.role == Role::Tool
            && parts
                .iter()
                .any(|part| !matches!(part, ObjectMessage::Text { .. }))
        {
            let id = message
                .tool_call_id
                .as_ref()
                .map(AsRef::as_ref)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| serde::ser::Error::custom("missing tool result ID"))?;
            use serde::ser::SerializeStruct;
            let mut wire = serializer.serialize_struct("ToolMessage", 3)?;
            wire.serialize_field("role", "tool")?;
            wire.serialize_field("tool_call_id", id)?;
            wire.serialize_field("content", &ToolContent(parts))?;
            wire.end()
        } else {
            serialize_message(message, serializer)
        }
    }
}

struct ToolContent<'a, S>(&'a [ObjectMessage<S>]);
impl<S: AsRef<str>> Serialize for ToolContent<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        if self
            .0
            .iter()
            .all(|part| !matches!(part, ObjectMessage::Text { .. }))
        {
            return serializer.serialize_str(
                crate::llm::text::request::image::PendingToolImages::empty_tool_text(self.0),
            );
        }
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(None)?;
        for part in self.0 {
            if let ObjectMessage::Text { text } = part {
                seq.serialize_element(&TextPart::new(text.as_ref()))?;
            }
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct TextPart<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

impl<'a> TextPart<'a> {
    fn new(text: &'a str) -> Self {
        Self { kind: "text", text }
    }
}

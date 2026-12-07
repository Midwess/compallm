use super::CollectionWire;
use super::tools::ToolTypeWire;
use crate::llm::text::component::*;
use crate::llm::text::protocol::copenai::request::ContentVisitor;
use compallm_serde_rules::borrowed;
use serde::{Deserialize, Serialize, Serializer};
use serde_with::{SerializeAs, serde_as};

#[serde_as]
#[derive(Serialize)]
#[serde(remote = "Message", deny_unknown_fields)]
pub(in crate::llm::text::protocol::openai_completion::request) struct MessageWire<
    T: Serialize + AsRef<str>,
> {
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
}

impl<S: Serialize + AsRef<str>> MessageWire<S> {
    pub(super) fn serialize_request<T: Serializer>(
        message: &Message<S>,
        serializer: T,
    ) -> Result<T::Ok, T::Error> {
        Message::serialize_chat_request_message(message, serializer, Self::serialize)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Role", rename_all = "snake_case")]
pub(in crate::llm::text::protocol::openai_completion::request) enum RoleWire {
    System,
    Developer,
    User,
    Assistant,
    Tool,
}

#[serde_as]
#[derive(Serialize)]
#[serde(remote = "Content", untagged)]
pub(super) enum ContentWire<T: Serialize + AsRef<str>> {
    Null,
    Text(T),
    Object(
        #[serde(serialize_with = "ContentWire::<T>::serialize_text_part_array")] ObjectMessage<T>,
    ),
    Array(#[serde_as(as = "Vec<ObjectMessageWire<T>>")] Vec<ObjectMessage<T>>),
    TextBlocksView(crate::json::JsonView<T>),
}

impl<T: Serialize + AsRef<str>> ContentWire<T> {
    fn serialize_text_part_array<S: Serializer>(
        part: &ObjectMessage<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        <[ObjectMessageWire<T>]>::serialize_as(std::slice::from_ref(part), serializer)
    }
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
            _ => return Err(serde::ser::Error::custom("unsupported chat content part")),
        }
        part.end()
    }
}

#[derive(Serialize)]
#[serde(remote = "ToolCall", deny_unknown_fields)]
struct ToolCallWire<T: Serialize + AsRef<str>> {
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

#[serde_as]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::openai_completion::request) struct MessageInput<'a> {
    #[serde(with = "RoleWire")]
    role: Role,
    #[serde(default, borrow, deserialize_with = "ContentVisitor::deserialize")]
    content: Option<Content<&'a str>>,
    #[serde(default, borrow)]
    #[serde_as(as = "Option<CollectionWire<serde_with::FromInto<ToolCallInput<'a>>>>")]
    tool_calls: Option<Collection<ToolCall<&'a str>, &'a str>>,
    #[serde(default, borrow, deserialize_with = "borrowed::optional_text")]
    tool_call_id: Option<&'a str>,
}

impl<'a> TryFrom<MessageInput<'a>> for Message<&'a str> {
    type Error = &'static str;
    fn try_from(value: MessageInput<'a>) -> Result<Self, Self::Error> {
        let value = Self {
            role: value.role,
            content: value.content,
            tool_calls: value.tool_calls,
            tool_call_id: value.tool_call_id,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: None,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::openai_completion::request) struct ToolCallInput<'a> {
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
    arguments: &'a str,
}
impl<'a> From<ToolCallInput<'a>> for ToolCall<&'a str> {
    fn from(v: ToolCallInput<'a>) -> Self {
        Self {
            id: v.id,
            kind: v.kind,
            function: FunctionCall {
                name: v.function.name,
                arguments: crate::json::JsonArgument::Text(v.function.arguments),
            },
        }
    }
}

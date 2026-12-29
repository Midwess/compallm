use super::image::{AnthropicImage, AnthropicSource};
use super::tool_result::{ResultInput, ResultOutput};
use super::{cache_control::CacheControl, history::Native};
use crate::json::{ArrayProjection, JsonArgument, JsonView, TextOrArray};
use crate::llm::text::component::ObjectMessage;
use crate::llm::text::component::{
    Collection, Content, FunctionCall, Message, ReasoningDetail, ReasoningDetailContent, Role,
    ToolCall, ToolType,
};
use serde::de::{DeserializeSeed, Error, SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum MessageRole {
    User,
    Assistant,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct MessageInput<'a> {
    role: MessageRole,
    #[serde(borrow)]
    content: Blocks<'a>,
}

#[derive(Default)]
struct Blocks<'a> {
    text: Option<&'a str>,
    multiple_text: bool,
    cached_text: bool,
    parts: Vec<ObjectMessage<&'a str>>,
    has_images: bool,
    call: Option<ToolCall<&'a str>>,
    result: Option<(&'a str, Content<&'a str>)>,
    reasoning: Option<ReasoningDetailContent<&'a str>>,
    result_count: usize,
    multiple_calls: bool,
    multiple_reasoning: bool,
    source: Option<JsonView<&'a str>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Image,
    Text,
    ToolUse,
    ToolResult,
    Thinking,
    RedactedThinking,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Block<'a> {
    #[serde(borrow)]
    source: Option<AnthropicSource<'a>>,
    #[serde(rename = "type")]
    kind: Kind,
    cache_control: Option<CacheControl>,
    #[serde(borrow)]
    text: Option<&'a str>,
    #[serde(borrow)]
    id: Option<&'a str>,
    #[serde(borrow)]
    name: Option<&'a str>,
    #[serde(borrow)]
    input: Option<JsonView<&'a str>>,
    #[serde(borrow)]
    tool_use_id: Option<&'a str>,
    is_error: Option<bool>,
    #[serde(borrow)]
    content: Option<ResultInput<'a>>,
    #[serde(borrow)]
    thinking: Option<&'a str>,
    #[serde(borrow)]
    signature: Option<&'a str>,
    #[serde(borrow)]
    data: Option<&'a str>,
}

impl<'de: 'a, 'a> Deserialize<'de> for Blocks<'a> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        Blocks::read_content(de, 0, false)
    }
}

impl Blocks<'_> {
    fn read_content<'de, D: Deserializer<'de>>(
        de: D,
        result_index: usize,
        collect_parts: bool,
    ) -> Result<Blocks<'de>, D::Error> {
        struct ReadBlocks(usize, bool);
        impl<'de> DeserializeSeed<'de> for ReadBlocks {
            type Value = Blocks<'de>;
            fn deserialize<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                deserializer.deserialize_seq(ContentVisitor(self.0, self.1))
            }
        }
        struct ContentVisitor(usize, bool);
        impl<'de> Visitor<'de> for ContentVisitor {
            type Value = Blocks<'de>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a string or supported Anthropic content blocks")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut blocks = Blocks::default();
                while let Some(block) = seq.next_element::<Block<'de>>()? {
                    let Block {
                        kind,
                        cache_control,
                        source,
                        text,
                        id,
                        name,
                        input,
                        tool_use_id,
                        is_error,
                        content,
                        thinking,
                        signature,
                        data,
                    } = block;
                    if cache_control.is_some() {
                        if !matches!(kind, Kind::Text) {
                            return Err(A::Error::custom("unsupported cache breakpoint block"));
                        }
                        blocks.cached_text = true;
                    }
                    if is_error.is_some() && !matches!(kind, Kind::ToolResult) {
                        return Err(A::Error::custom("is_error requires a tool result"));
                    }
                    if matches!(kind, Kind::Image) {
                        if text.is_some()
                            || id.is_some()
                            || name.is_some()
                            || input.is_some()
                            || tool_use_id.is_some()
                            || content.is_some()
                            || thinking.is_some()
                            || signature.is_some()
                            || data.is_some()
                        {
                            return Err(A::Error::custom("invalid Anthropic image block"));
                        }
                        let source = source
                            .ok_or_else(|| A::Error::custom("missing image source"))?
                            .try_into()
                            .map_err(A::Error::custom)?;
                        blocks.has_images = true;
                        if self.1 {
                            blocks.parts.push(ObjectMessage::Image { source });
                        }
                        continue;
                    }
                    if source.is_some() {
                        return Err(A::Error::custom("unexpected image source"));
                    }
                    match (
                        kind,
                        text,
                        id,
                        name,
                        input,
                        tool_use_id,
                        content,
                        thinking,
                        signature,
                        data,
                    ) {
                        (
                            Kind::Text,
                            Some(text),
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                        ) => {
                            if self.1 {
                                blocks.parts.push(ObjectMessage::Text { text });
                            }
                            blocks.multiple_text |= blocks.text.is_some();
                            blocks.text = Some(text);
                        }
                        (
                            Kind::ToolUse,
                            None,
                            Some(id),
                            Some(name),
                            Some(input),
                            None,
                            None,
                            None,
                            None,
                            None,
                        ) if !id.is_empty() && !name.is_empty() => {
                            blocks.multiple_calls |= blocks.call.is_some();
                            blocks.call = Some(ToolCall {
                                id,
                                kind: ToolType::Function,
                                function: FunctionCall {
                                    name,
                                    arguments: JsonArgument::Value(input),
                                },
                            });
                        }
                        (
                            Kind::ToolResult,
                            None,
                            None,
                            None,
                            None,
                            Some(id),
                            content,
                            None,
                            None,
                            None,
                        ) if !id.is_empty() && blocks.text.is_none() && !blocks.has_images => {
                            if blocks.result_count == self.0 {
                                blocks.result =
                                    Some((id, content.map_or(Content::Text(""), |value| value.0)));
                            }
                            blocks.result_count += 1;
                        }
                        (
                            Kind::Thinking,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            Some(text),
                            Some(signature),
                            None,
                        ) => {
                            blocks.multiple_reasoning |= blocks.reasoning.is_some();
                            blocks.reasoning = Some(ReasoningDetailContent::Text {
                                text,
                                signature: Some(signature),
                            })
                        }
                        (
                            Kind::RedactedThinking,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            Some(data),
                        ) => {
                            blocks.multiple_reasoning |= blocks.reasoning.is_some();
                            blocks.reasoning = Some(ReasoningDetailContent::Encrypted { data })
                        }
                        _ => return Err(A::Error::custom("unsupported Anthropic content block")),
                    }
                }
                Ok(blocks)
            }
        }
        Ok(
            match JsonView::deserialize_text_or_array(de, ReadBlocks(result_index, collect_parts))?
            {
                TextOrArray::Text(text) => Blocks {
                    text: Some(text),
                    ..Default::default()
                },
                TextOrArray::Array(source, mut blocks) => {
                    blocks.source = Some(source);
                    blocks
                }
            },
        )
    }
}

impl MessageInput<'_> {
    pub(in crate::llm::text::protocol::anthropic::request) fn has_images(&self) -> bool {
        self.content.has_images
    }
    pub(in crate::llm::text::protocol::anthropic::request) fn component_count(&self) -> usize {
        let count = self.content.result_count;
        if count == 0 {
            1
        } else {
            count + usize::from(self.content.text.is_some() || self.content.has_images)
        }
    }
}

pub(in crate::llm::text::protocol::anthropic::request) struct TurnComponent(pub usize, pub bool);

impl<'de> DeserializeSeed<'de> for TurnComponent {
    type Value = MessageInput<'de>;

    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "lowercase")]
        enum Field {
            Role,
            Content,
        }

        struct ResultVisitor(usize, bool);
        impl<'de> Visitor<'de> for ResultVisitor {
            type Value = MessageInput<'de>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an Anthropic message containing tool results")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                struct ResultContent(usize, bool);
                impl<'de> DeserializeSeed<'de> for ResultContent {
                    type Value = Blocks<'de>;
                    fn deserialize<D: Deserializer<'de>>(
                        self,
                        de: D,
                    ) -> Result<Self::Value, D::Error> {
                        Blocks::read_content(de, self.0, self.1)
                    }
                }
                let mut role = None;
                let mut content = None;
                while let Some(field) = map.next_key()? {
                    match field {
                        Field::Role if role.is_none() => role = Some(map.next_value()?),
                        Field::Content if content.is_none() => {
                            content = Some(map.next_value_seed(ResultContent(self.0, self.1))?)
                        }
                        _ => return Err(A::Error::custom("duplicate Anthropic message field")),
                    }
                }
                Ok(MessageInput {
                    role: role.ok_or_else(|| A::Error::missing_field("role"))?,
                    content: content.ok_or_else(|| A::Error::missing_field("content"))?,
                })
            }
        }
        de.deserialize_struct(
            "MessageInput",
            &["role", "content"],
            ResultVisitor(self.0, self.1),
        )
    }
}

impl<'a> MessageInput<'a> {
    pub(in crate::llm::text::protocol::anthropic::request) fn into_message(
        self,
    ) -> Result<Message<&'a str>, &'static str> {
        let value = self;
        let Blocks {
            text,
            multiple_text,
            cached_text,
            parts,
            has_images,
            result_count,
            call,
            result,
            reasoning,
            multiple_calls,
            multiple_reasoning,
            source,
            ..
        } = value.content;
        if cached_text
            && (has_images
                || (matches!(value.role, MessageRole::Assistant)
                    && (call.is_some() || reasoning.is_some())))
        {
            return Err("unsupported cache breakpoint in mixed turn");
        }
        if cached_text && matches!(value.role, MessageRole::Assistant) {
            return Ok(Message {
                role: Role::Assistant,
                content: Some(Content::TextBlocksView(
                    source.ok_or("missing Anthropic content array")?,
                )),
                tool_calls: None,
                tool_call_id: None,
                reasoning: None,
                reasoning_content: None,
                reasoning_details: None,
            });
        }
        if has_images
            && (!matches!(value.role, MessageRole::User) || call.is_some() || reasoning.is_some())
        {
            return Err("Anthropic images require a user message");
        }
        if has_images && result.is_none() {
            return Ok(Message {
                role: Role::User,
                content: Some(Content::Array(parts)),
                tool_calls: None,
                tool_call_id: None,
                reasoning: None,
                reasoning_content: None,
                reasoning_details: None,
            });
        }
        if multiple_text && !matches!(value.role, MessageRole::User) {
            return Err("multiple Anthropic text blocks require a user message");
        }
        if matches!(value.role, MessageRole::User)
            && text.is_some()
            && (multiple_text || cached_text || result_count != 0)
            && result.is_none()
            && call.is_none()
            && reasoning.is_none()
        {
            let source = source.ok_or("missing Anthropic content array")?;
            let blocks = if result_count == 0 {
                source
            } else {
                source.projected(ArrayProjection::Text)
            };
            return Ok(Message {
                role: Role::User,
                content: Some(Content::TextBlocksView(blocks)),
                tool_calls: None,
                tool_call_id: None,
                reasoning: None,
                reasoning_content: None,
                reasoning_details: None,
            });
        }
        let (role, text, tool_call_id) = match (value.role, text, result) {
            (MessageRole::User, _, Some((id, result))) if call.is_none() && reasoning.is_none() => {
                (Role::Tool, Some(result), Some(id))
            }
            (MessageRole::User, Some(text), None) if call.is_none() && reasoning.is_none() => {
                (Role::User, Some(Content::Text(text)), None)
            }
            (MessageRole::Assistant, text, None)
                if text.is_some() || call.is_some() || reasoning.is_some() =>
            {
                (Role::Assistant, text.map(Content::Text), None)
            }
            _ => return Err("unsupported Anthropic message content"),
        };
        Ok(Message {
            role,
            content: text,
            tool_calls: if multiple_calls {
                Some(Collection::View(
                    source
                        .ok_or("missing Anthropic content array")?
                        .projected(ArrayProjection::ToolUse),
                ))
            } else {
                call.map(Collection::Single)
            },
            tool_call_id,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: if multiple_reasoning {
                Some(Collection::View(
                    source
                        .ok_or("missing Anthropic content array")?
                        .projected(ArrayProjection::Thinking),
                ))
            } else {
                reasoning.map(|content| {
                    Collection::Single(ReasoningDetail {
                        content,
                        id: None,
                        format: Some("anthropic-claude-v1"),
                        index: None,
                    })
                })
            },
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::anthropic::request) enum BlockOutput<'a, S> {
    Thinking {
        thinking: &'a str,
        signature: &'a str,
    },
    RedactedThinking {
        data: &'a str,
    },
    ToolUse {
        id: &'a str,
        name: &'a str,
        input: JsonView<&'a str>,
    },
    ToolResult {
        tool_use_id: &'a str,
        content: ResultOutput<'a, S>,
    },
}

enum ContentOutput<'a, S> {
    Text(&'a str),
    TextBlocks(ResultOutput<'a, S>),
    Media(&'a [ObjectMessage<S>]),
    Assistant {
        text: Option<ResultOutput<'a, S>>,
        calls: &'a [ToolCall<S>],
        reasoning: &'a [ReasoningDetail<S>],
        call_view: Option<JsonView<&'a str>>,
        reasoning_view: Option<JsonView<&'a str>>,
    },
}

impl<T: AsRef<str>> Serialize for ContentOutput<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::TextBlocks(blocks) => blocks.serialize(serializer),
            Self::Media(parts) => {
                #[derive(Serialize)]
                #[serde(
                    tag = "type",
                    rename_all = "lowercase",
                    bound(serialize = "T: AsRef<str>")
                )]
                enum Part<'a, T> {
                    Text { text: &'a str },
                    Image { source: AnthropicImage<'a, T> },
                }
                let mut seq = serializer.serialize_seq(Some(parts.len()))?;
                for part in *parts {
                    let wire = match part {
                        ObjectMessage::Text { text } => Part::Text {
                            text: text.as_ref(),
                        },
                        ObjectMessage::Image { source } => Part::Image {
                            source: AnthropicImage(source),
                        },
                        _ => {
                            return Err(serde::ser::Error::custom(
                                "unsupported Anthropic content part",
                            ));
                        }
                    };
                    seq.serialize_element(&wire)?;
                }
                seq.end()
            }
            Self::Assistant {
                text,
                calls,
                reasoning,
                call_view,
                reasoning_view,
            } => {
                let mut seq = serializer.serialize_seq(None)?;
                if let Some(view) = reasoning_view {
                    Native::write_reasoning(&mut seq, *view)?;
                }
                for detail in *reasoning {
                    seq.serialize_element(
                        &BlockOutput::reasoning_block(detail).map_err(serde::ser::Error::custom)?,
                    )?;
                }
                if let Some(text) = text {
                    text.write_text_blocks(&mut seq)?;
                }
                if let Some(view) = call_view {
                    Native::write_calls(&mut seq, *view)?;
                }
                for call in *calls {
                    seq.serialize_element(
                        &BlockOutput::tool_block(call).map_err(serde::ser::Error::custom)?,
                    )?;
                }
                seq.end()
            }
        }
    }
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::anthropic::request) struct MessageOutput<'a, S: AsRef<str>> {
    role: &'static str,
    content: ContentOutput<'a, S>,
}

impl BlockOutput<'_, ()> {
    fn blocks<T, S: AsRef<str>>(
        value: Option<&Collection<T, S>>,
    ) -> Result<(&[T], Option<JsonView<&str>>), &'static str> {
        match value {
            None => Ok((&[], None)),
            Some(Collection::Single(value)) => Ok((std::slice::from_ref(value), None)),
            Some(Collection::Owned(values)) => Ok((values, None)),
            Some(Collection::View(view)) => Ok((&[], Some(view.borrowed()))),
        }
    }

    fn reasoning_block<S: AsRef<str>>(
        detail: &ReasoningDetail<S>,
    ) -> Result<BlockOutput<'_, S>, &'static str> {
        if !Native::valid_reasoning_metadata(
            detail.format.as_ref().map(AsRef::as_ref),
            detail.id.is_some(),
            detail.index,
        ) {
            return Err("unsupported thinking metadata");
        }
        match &detail.content {
            ReasoningDetailContent::Text {
                text,
                signature: Some(signature),
            } => Ok(BlockOutput::Thinking {
                thinking: text.as_ref(),
                signature: signature.as_ref(),
            }),
            ReasoningDetailContent::Encrypted { data } => Ok(BlockOutput::RedactedThinking {
                data: data.as_ref(),
            }),
            _ => Err("unsupported thinking block"),
        }
    }

    fn tool_block<S: AsRef<str>>(call: &ToolCall<S>) -> Result<BlockOutput<'_, S>, &'static str> {
        let input = match &call.function.arguments {
            JsonArgument::Value(input) => input.borrowed(),
            JsonArgument::Text(input) => {
                JsonView::try_from(input.as_ref()).map_err(|_| "invalid tool input")?
            }
        };
        if input.members().is_none()
            || call.id.as_ref().is_empty()
            || call.function.name.as_ref().is_empty()
        {
            return Err("invalid tool use");
        }
        Ok(BlockOutput::ToolUse {
            id: call.id.as_ref(),
            name: call.function.name.as_ref(),
            input,
        })
    }
}

impl<'a, S: AsRef<str>> BlockOutput<'a, S> {
    pub(in crate::llm::text::protocol::anthropic::request) fn tool_result(
        value: &'a Message<S>,
    ) -> Result<Self, &'static str> {
        if value.reasoning.is_some() || value.reasoning_content.is_some() {
            return Err("unsupported reasoning format");
        }
        let tool_use_id = value
            .tool_call_id
            .as_ref()
            .map(AsRef::as_ref)
            .filter(|id| !id.is_empty())
            .ok_or("missing tool result ID")?;
        if value.tool_calls.is_some() || value.reasoning_details.is_some() {
            return Err("unsupported tool result metadata");
        }
        let content = ResultOutput::try_from(
            value
                .content
                .as_ref()
                .ok_or("missing tool result content")?,
        )?;
        Ok(Self::ToolResult {
            tool_use_id,
            content,
        })
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a Message<S>> for MessageOutput<'a, S> {
    type Error = &'static str;

    fn try_from(value: &'a Message<S>) -> Result<Self, Self::Error> {
        if value.reasoning.is_some() || value.reasoning_content.is_some() {
            return Err("unsupported reasoning format");
        }
        if value.role == Role::User
            && value.tool_calls.is_none()
            && value.tool_call_id.is_none()
            && value.reasoning_details.is_none()
            && let Some(
                content @ (Content::TextBlocksView(_) | Content::Object(_) | Content::Array(_)),
            ) = &value.content
        {
            let content = match content {
                Content::Object(part @ ObjectMessage::Image { .. }) => {
                    ContentOutput::Media(std::slice::from_ref(part))
                }
                Content::Array(parts)
                    if parts
                        .iter()
                        .any(|part| matches!(part, ObjectMessage::Image { .. })) =>
                {
                    ContentOutput::Media(parts)
                }
                _ => ContentOutput::TextBlocks(ResultOutput::try_from(content)?),
            };
            return Ok(Self {
                role: "user",
                content,
            });
        }
        if value.role == Role::Assistant
            && value.tool_calls.is_none()
            && value.tool_call_id.is_none()
            && value.reasoning_details.is_none()
            && let Some(content @ Content::TextBlocksView(_)) = &value.content
        {
            return Ok(Self {
                role: "assistant",
                content: ContentOutput::TextBlocks(ResultOutput::try_from(content)?),
            });
        }
        if value.tool_call_id.is_some() {
            return Err("unexpected tool result ID");
        }
        let (role, content) = match value.role {
            Role::Assistant if value.tool_calls.is_some() || value.reasoning_details.is_some() => {
                let text = match &value.content {
                    None | Some(Content::Null) => None,
                    Some(Content::Text(text)) if text.as_ref().is_empty() => None,
                    Some(content) => Some(ResultOutput::try_from(content)?),
                };
                let (calls, call_view) = BlockOutput::blocks(value.tool_calls.as_ref())?;
                let (reasoning, reasoning_view) =
                    BlockOutput::blocks(value.reasoning_details.as_ref())?;
                (
                    "assistant",
                    ContentOutput::Assistant {
                        text,
                        calls,
                        reasoning,
                        call_view,
                        reasoning_view,
                    },
                )
            }
            Role::User | Role::System | Role::Assistant
                if value.tool_calls.is_none() && value.reasoning_details.is_none() =>
            {
                let Some(Content::Text(text)) = &value.content else {
                    return Err("expected text content");
                };
                (
                    match value.role {
                        Role::System => "system",
                        Role::User => "user",
                        _ => "assistant",
                    },
                    ContentOutput::Text(text.as_ref()),
                )
            }
            _ => return Err("unsupported Anthropic message"),
        };
        Ok(Self { role, content })
    }
}

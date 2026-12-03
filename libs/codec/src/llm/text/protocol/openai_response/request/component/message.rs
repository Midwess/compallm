use crate::json::JsonView;
use crate::llm::text::component::*;
use compallm_serde_rules::borrowed;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Message,
    FunctionCall,
    FunctionCallOutput,
    Reasoning,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MessageRole {
    System,
    Developer,
    User,
    Assistant,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::openai_response::request) struct MessageInput<'a> {
    #[serde(rename = "type")]
    kind: Option<Kind>,
    role: Option<MessageRole>,
    #[serde(default, borrow, deserialize_with = "read_content")]
    content: Option<Content<&'a str>>,
    #[serde(default, borrow, deserialize_with = "borrowed::present_text")]
    call_id: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::present_text")]
    name: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::present_text")]
    arguments: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::present_text")]
    output: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::present_text")]
    id: Option<&'a str>,
    #[serde(default, borrow, deserialize_with = "borrowed::present_text")]
    encrypted_content: Option<&'a str>,
    #[serde(borrow)]
    summary: Option<SummaryArray<'a>>,
}

fn read_content<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<Content<&'de str>>, D::Error> {
    use crate::llm::text::component::image::ChatImage;
    use borrowed::Text;
    use serde::de::{Error, SeqAccess, Visitor};
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Part<'a> {
        #[serde(rename = "type")]
        kind: Kind,
        #[serde(borrow)]
        text: Option<Text<'a>>,
        #[serde(borrow)]
        image_url: Option<Text<'a>>,
        #[serde(rename = "detail")]
        #[serde(borrow)]
        _detail: Option<Text<'a>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Kind {
        InputText,
        InputImage,
        OutputText,
    }
    struct Read;
    impl<'de> Visitor<'de> for Read {
        type Value = Option<Content<&'de str>>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("text or Responses input parts")
        }
        fn visit_borrowed_str<E: Error>(self, value: &'de str) -> Result<Self::Value, E> {
            Ok(Some(Content::Text(value)))
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut parts = Vec::new();
            while let Some(part) = seq.next_element::<Part<'de>>()? {
                parts.push(match (part.kind, part.text, part.image_url) {
                    (Kind::InputText | Kind::OutputText, Some(Text(text)), None) => {
                        ObjectMessage::Text { text }
                    }
                    (Kind::InputImage, None, Some(url)) => ObjectMessage::Image {
                        source: ChatImage { url }.try_into().map_err(A::Error::custom)?,
                    },
                    _ => return Err(A::Error::custom("invalid Responses input part")),
                });
            }
            Ok(Some(Content::Array(parts)))
        }
    }
    de.deserialize_any(Read)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SummaryInput<'a> {
    #[serde(rename = "type")]
    _kind: SummaryKind,
    #[serde(borrow, deserialize_with = "borrowed::text")]
    #[serde(rename = "text")]
    _text: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum SummaryKind {
    SummaryText,
}

struct SummaryArray<'a>(JsonView<&'a str>);

impl<'de: 'a, 'a> Deserialize<'de> for SummaryArray<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Validate;
        impl<'de> serde::de::DeserializeSeed<'de> for Validate {
            type Value = ();
            fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<(), D::Error> {
                compallm_serde_rules::deserialize::validate_sequence::<SummaryInput<'de>, D>(de)
            }
        }
        JsonView::deserialize_collection(de, Validate).map(Self)
    }
}

impl<'a> MessageInput<'a> {
    pub(in crate::llm::text::protocol::openai_response::request) fn into_message(
        self,
        scratch: &'a mut Vec<u8>,
    ) -> Result<Message<&'a str>, &'static str> {
        let v = self;
        if !matches!(v.kind, Some(Kind::Reasoning))
            && (v.id.is_some() || v.summary.is_some() || v.encrypted_content.is_some())
        {
            return Err("unexpected reasoning fields");
        }
        if v.call_id.is_some_and(str::is_empty) || v.name.is_some_and(str::is_empty) {
            return Err("empty call identity");
        }
        let mut message = Message {
            role: Role::User,
            content: None,
            tool_calls: None,
            tool_call_id: None,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: None,
        };
        match v.kind.unwrap_or(Kind::Message) {
            Kind::Reasoning
                if v.role.is_none()
                    && v.content.is_none()
                    && v.call_id.is_none()
                    && v.name.is_none()
                    && v.arguments.is_none()
                    && v.output.is_none() =>
            {
                let id =
                    v.id.filter(|id| !id.is_empty())
                        .ok_or("missing reasoning item id")?;
                let data = v.encrypted_content;
                if data == Some("") {
                    return Err("empty encrypted reasoning");
                }
                let summary = v.summary.ok_or("missing reasoning summary array")?.0;
                let empty = summary
                    .items()
                    .is_some_and(|mut items| items.next().is_none());
                message.role = Role::Assistant;
                message.reasoning_details = Some(match (empty, data) {
                    (true, Some(data)) => Collection::Single(ReasoningDetail {
                        content: ReasoningDetailContent::Encrypted { data },
                        id: Some(id),
                        format: Some("openai-responses-v1"),
                        index: None,
                    }),
                    (true, None) => return Err("empty reasoning item"),
                    (false, data) => {
                        Collection::View(normalize_reasoning(summary, id, data, scratch)?)
                    }
                });
            }
            Kind::Message
                if v.call_id.is_none()
                    && v.name.is_none()
                    && v.arguments.is_none()
                    && v.output.is_none() =>
            {
                message.role = match v.role.ok_or("missing role")? {
                    MessageRole::System => Role::System,
                    MessageRole::Developer => Role::Developer,
                    MessageRole::User => Role::User,
                    MessageRole::Assistant => Role::Assistant,
                };
                message.content = Some(v.content.ok_or("missing content")?);
            }
            Kind::FunctionCall if v.role.is_none() && v.content.is_none() && v.output.is_none() => {
                message.role = Role::Assistant;
                message.tool_calls = Some(Collection::Single(ToolCall {
                    id: v.call_id.ok_or("missing call id")?,
                    kind: ToolType::Function,
                    function: FunctionCall {
                        name: v.name.ok_or("missing function name")?,
                        arguments: crate::json::JsonArgument::Text(
                            v.arguments.ok_or("missing arguments")?,
                        ),
                    },
                }));
            }
            Kind::FunctionCallOutput
                if v.role.is_none()
                    && v.content.is_none()
                    && v.name.is_none()
                    && v.arguments.is_none() =>
            {
                message.role = Role::Tool;
                message.tool_call_id = Some(v.call_id.ok_or("missing call id")?);
                message.content = Some(Content::Text(v.output.ok_or("missing output")?));
            }
            _ => return Err("invalid input item"),
        }
        Ok(message)
    }
}

fn normalize_reasoning<'a>(
    summary: JsonView<&str>,
    id: &str,
    data: Option<&str>,
    scratch: &'a mut Vec<u8>,
) -> Result<JsonView<&'a str>, &'static str> {
    #[derive(Serialize)]
    struct Canonical<'a> {
        #[serde(rename = "type")]
        kind: &'static str,
        format: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        summary: Option<JsonView<&'a str>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        data: Option<&'a str>,
    }
    scratch.clear();
    scratch.push(b'[');
    for (index, item) in summary
        .items()
        .ok_or("invalid reasoning summary")?
        .enumerate()
    {
        if index != 0 {
            scratch.push(b',');
        }
        let (_, summary) = item
            .members()
            .and_then(|mut fields| {
                fields.find(|(key, _)| {
                    key.decode_string(&mut [0; 4])
                        .is_ok_and(|key| key == "text")
                })
            })
            .ok_or("missing reasoning summary text")?;
        #[cfg(feature = "copy-profile")]
        crate::json::copy_profile::record_normalized_input(summary.as_str().len());
        serde_json::to_writer(
            &mut *scratch,
            &Canonical {
                kind: "reasoning.summary",
                format: "openai-responses-v1",
                summary: Some(summary),
                id: (index == 0 && data.is_none()).then_some(id),
                data: None,
            },
        )
        .map_err(|_| "cannot normalize reasoning summary")?;
    }
    if let Some(data) = data {
        scratch.push(b',');
        #[cfg(feature = "copy-profile")]
        crate::json::copy_profile::record_normalized_input(id.len() + data.len());
        serde_json::to_writer(
            &mut *scratch,
            &Canonical {
                kind: "reasoning.encrypted",
                format: "openai-responses-v1",
                summary: None,
                id: Some(id),
                data: Some(data),
            },
        )
        .map_err(|_| "cannot normalize encrypted reasoning")?;
    } else {
        #[cfg(feature = "copy-profile")]
        crate::json::copy_profile::record_normalized_input(id.len());
    }
    scratch.push(b']');
    Ok(JsonView::from_validated(
        std::str::from_utf8(scratch).map_err(|_| "invalid reasoning JSON")?,
    ))
}

#[derive(Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::openai_response::request) enum MessageOutput<'a, S: AsRef<str>> {
    Message {
        role: &'static str,
        content: &'a str,
    },
    Multipart {
        role: &'static str,
        content: InputParts<'a, S>,
    },
    Call {
        #[serde(rename = "type")]
        kind: &'static str,
        call_id: &'a str,
        name: &'a str,
        arguments: &'a str,
    },
    RawCall(super::serialize::RawCall<'a>),
    Result {
        #[serde(rename = "type")]
        kind: &'static str,
        call_id: &'a str,
        output: &'a str,
    },
}

#[derive(Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::openai_response::request) enum ReasoningItemOutput<'a, S> {
    Typed(ReasoningOutput<Summaries<'a, S>, &'a str>),
    View(ReasoningOutput<ViewSummaries<'a>, JsonView<&'a str>>),
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::openai_response::request) struct ReasoningOutput<T, V> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: V,
    summary: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    encrypted_content: Option<V>,
}

pub(in crate::llm::text::protocol::openai_response::request) struct Summaries<'a, S>(
    &'a [ReasoningDetail<S>],
);
pub(in crate::llm::text::protocol::openai_response::request) struct ViewSummaries<'a>(
    JsonView<&'a str>,
);

type RawDetail<'a> = (&'static str, Option<JsonView<&'a str>>, JsonView<&'a str>);

fn raw_detail(part: JsonView<&str>) -> Result<RawDetail<'_>, &'static str> {
    let (mut kind, mut format, mut id, mut summary, mut data) = (None, false, None, None, None);
    for (key, value) in part.members().ok_or("expected reasoning detail object")? {
        match key
            .decode_string(&mut [0; 8])
            .map_err(|_| "invalid reasoning key")?
        {
            "type" => {
                kind = Some(
                    match value
                        .decode_string(&mut [0; 32])
                        .map_err(|_| "invalid reasoning type")?
                    {
                        "reasoning.summary" | "summary" => "summary",
                        "reasoning.encrypted" | "encrypted" => "encrypted",
                        _ => return Err("unsupported reasoning type"),
                    },
                )
            }
            "format" => {
                format = value
                    .decode_string(&mut [0; 32])
                    .is_ok_and(|value| value == "openai-responses-v1")
            }
            "id" => id = Some(value),
            "summary" => summary = Some(value),
            "data" => data = Some(value),
            _ => {}
        }
    }
    if !format {
        return Err("invalid OpenAI reasoning format");
    }
    match (kind, id, summary, data) {
        (Some("summary"), id, Some(text), None)
            if is_nonempty_json_text(text) || text.as_str() == "\"\"" =>
        {
            Ok(("summary", id.filter(|id| is_nonempty_json_text(*id)), text))
        }
        (Some("encrypted"), Some(id), None, Some(data))
            if is_nonempty_json_text(id) && is_nonempty_json_text(data) =>
        {
            Ok(("encrypted", Some(id), data))
        }
        _ => Err("invalid OpenAI reasoning detail"),
    }
}

fn is_nonempty_json_text(view: JsonView<&str>) -> bool {
    view.as_str().starts_with('"') && view.as_str().len() > 2
}

impl Serialize for ViewSummaries<'_> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use serde::ser::SerializeSeq;
        #[derive(Serialize)]
        struct Summary<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            text: JsonView<&'a str>,
        }
        let mut seq = serializer.serialize_seq(None)?;
        for part in self.0.items().into_iter().flatten() {
            let (kind, _, text) = raw_detail(part).map_err(serde::ser::Error::custom)?;
            if kind == "summary" {
                seq.serialize_element(&Summary {
                    kind: "summary_text",
                    text,
                })?;
            }
        }
        seq.end()
    }
}

impl<S: AsRef<str>> Serialize for Summaries<'_, S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use serde::ser::SerializeSeq;
        #[derive(Serialize)]
        struct Summary<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            text: &'a str,
        }
        let mut seq = serializer.serialize_seq(None)?;
        for detail in self.0 {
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

pub(in crate::llm::text::protocol::openai_response::request) fn reasoning_output<S: AsRef<str>>(
    value: &Message<S>,
) -> Result<Option<ReasoningItemOutput<'_, S>>, &'static str> {
    if value.reasoning_details.is_some() && value.role != Role::Assistant {
        return Err("OpenAI reasoning requires an assistant message");
    }
    let details = match &value.reasoning_details {
        None => return Ok(None),
        Some(Collection::Single(detail)) => std::slice::from_ref(detail),
        Some(Collection::Owned(details)) => details,
        Some(Collection::View(view)) => {
            let view = view.borrowed();
            let mut encrypted_content = None;
            let mut item_id = None;
            for part in view.items().ok_or("expected reasoning array")? {
                let (kind, id, data) = raw_detail(part)?;
                if let Some(id) = id {
                    if item_id
                        .is_some_and(|previous: JsonView<&str>| previous.as_str() != id.as_str())
                    {
                        return Err("conflicting reasoning item IDs");
                    }
                    item_id = Some(id);
                }
                if kind == "encrypted" && encrypted_content.replace(data).is_some() {
                    return Err("multiple encrypted reasoning details");
                }
            }
            let id = item_id.ok_or("missing reasoning item id")?;
            return Ok(Some(ReasoningItemOutput::View(ReasoningOutput {
                kind: "reasoning",
                id,
                summary: ViewSummaries(view),
                encrypted_content,
            })));
        }
    };
    let mut encrypted_content = None;
    let mut item_id = None;
    for detail in details {
        if detail.format.as_ref().map(AsRef::as_ref) != Some("openai-responses-v1") {
            return Err("invalid OpenAI reasoning format");
        }
        if let Some(id) = detail.id.as_ref().map(AsRef::as_ref) {
            if id.is_empty() || item_id.is_some_and(|previous| previous != id) {
                return Err("invalid or conflicting reasoning item ID");
            }
            item_id = Some(id);
        }
        match &detail.content {
            ReasoningDetailContent::Encrypted { data }
                if !data.as_ref().is_empty() && encrypted_content.is_none() =>
            {
                encrypted_content = Some(data.as_ref());
            }
            ReasoningDetailContent::Summary { .. } => {}
            _ => return Err("unsupported reasoning history"),
        }
    }
    let id = item_id.ok_or("missing reasoning item id")?;
    Ok(Some(ReasoningItemOutput::Typed(ReasoningOutput {
        kind: "reasoning",
        id,
        summary: Summaries(details),
        encrypted_content,
    })))
}

impl<'a, S: AsRef<str>> TryFrom<(&'a Message<S>, usize)> for MessageOutput<'a, S> {
    type Error = &'static str;
    fn try_from((value, index): (&'a Message<S>, usize)) -> Result<Self, Self::Error> {
        if value.reasoning.is_some() || value.reasoning_content.is_some() {
            return Err("unsupported reasoning history");
        }
        if let Some(calls) = &value.tool_calls {
            if value.role != Role::Assistant || value.tool_call_id.is_some() {
                return Err("invalid tool message");
            }
            let text = matches!(value.content, Some(Content::Text(_)));
            if text && index == 0 {
                let Some(Content::Text(content)) = &value.content else {
                    unreachable!()
                };
                return Ok(Self::Message {
                    role: "assistant",
                    content: content.as_ref(),
                });
            }
            if value
                .content
                .as_ref()
                .is_some_and(|v| !matches!(v, Content::Text(_) | Content::Null))
            {
                return Err("unsupported content");
            }
            let index = index - usize::from(text);
            let call = match calls {
                Collection::Single(call) if index == 0 => call,
                Collection::Owned(calls) => calls.get(index).ok_or("missing call")?,
                Collection::View(view) => {
                    return Ok(Self::RawCall(super::serialize::RawCall(
                        view.borrowed()
                            .items()
                            .and_then(|mut items| items.nth(index))
                            .ok_or("missing call")?,
                    )));
                }
                _ => return Err("missing call"),
            };
            if call.id.as_ref().is_empty() || call.function.name.as_ref().is_empty() {
                return Err("invalid call");
            }
            return Ok(Self::Call {
                kind: "function_call",
                call_id: call.id.as_ref(),
                name: call.function.name.as_ref(),
                arguments: call.function.arguments.as_ref(),
            });
        }
        if value.role == Role::User && value.tool_call_id.is_none() {
            match &value.content {
                Some(Content::Array(parts)) => {
                    return Ok(Self::Multipart {
                        role: "user",
                        content: InputParts(parts),
                    });
                }
                Some(Content::Object(part)) => {
                    return Ok(Self::Multipart {
                        role: "user",
                        content: InputParts(std::slice::from_ref(part)),
                    });
                }
                _ => {}
            }
        }
        let Some(Content::Text(content)) = &value.content else {
            return Err("expected text");
        };
        if value.role == Role::Tool {
            return Ok(Self::Result {
                kind: "function_call_output",
                call_id: value
                    .tool_call_id
                    .as_ref()
                    .filter(|id| !id.as_ref().is_empty())
                    .ok_or("missing call id")?
                    .as_ref(),
                output: content.as_ref(),
            });
        }
        if value.tool_call_id.is_some() {
            return Err("unexpected call id");
        }
        Ok(Self::Message {
            role: match value.role {
                Role::System => "system",
                Role::Developer => "developer",
                Role::User => "user",
                Role::Assistant => "assistant",
                _ => return Err("invalid role"),
            },
            content: content.as_ref(),
        })
    }
}
pub(in crate::llm::text::protocol::openai_response::request) fn item_count<S: AsRef<str>>(
    value: &Message<S>,
) -> usize {
    match &value.tool_calls {
        None if value.role == Role::Assistant
            && value.reasoning_details.is_some()
            && matches!(value.content, None | Some(Content::Null))
            && value.tool_call_id.is_none() =>
        {
            0
        }
        None => 1,
        Some(calls) => {
            usize::from(matches!(value.content, Some(Content::Text(_))))
                + match calls {
                    Collection::Single(_) => 1,
                    Collection::Owned(v) => v.len(),
                    Collection::View(v) => v.borrowed().items().map_or(0, Iterator::count),
                }
        }
    }
}

pub(in crate::llm::text::protocol::openai_response::request) struct InputParts<'a, S>(
    &'a [ObjectMessage<S>],
);
impl<S: AsRef<str>> Serialize for InputParts<'_, S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use crate::llm::text::component::image::ImageUrl;
        use serde::ser::SerializeSeq;
        #[derive(Serialize)]
        #[serde(
            tag = "type",
            rename_all = "snake_case",
            bound(serialize = "S: AsRef<str>")
        )]
        enum Part<'a, S> {
            InputText { text: &'a str },
            InputImage { image_url: ImageUrl<'a, S> },
        }
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for part in self.0 {
            let wire = match part {
                ObjectMessage::Text { text } => Part::InputText {
                    text: text.as_ref(),
                },
                ObjectMessage::Image { source } => Part::InputImage {
                    image_url: ImageUrl(source),
                },
                _ => {
                    return Err(serde::ser::Error::custom(
                        "unsupported Responses content part",
                    ));
                }
            };
            seq.serialize_element(&wire)?;
        }
        seq.end()
    }
}

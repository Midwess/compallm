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
    #[serde(default, borrow, deserialize_with = "borrowed::present_text")]
    content: Option<&'a str>,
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
                let data = v
                    .encrypted_content
                    .filter(|data| !data.is_empty())
                    .ok_or("missing encrypted reasoning")?;
                let summary = v.summary.ok_or("missing reasoning summary array")?;
                let encrypted = ReasoningDetail {
                    content: ReasoningDetailContent::Encrypted { data },
                    id: Some(id),
                    format: Some("openai-responses-v1"),
                    index: None,
                };
                message.role = Role::Assistant;
                message.reasoning_details = Some(
                    if summary
                        .0
                        .items()
                        .is_some_and(|mut items| items.next().is_none())
                    {
                        Collection::Single(encrypted)
                    } else {
                        Collection::View(normalize_reasoning(summary.0, id, data, scratch)?)
                    },
                );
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
                message.content = Some(Content::Text(v.content.ok_or("missing content")?));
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
    data: &str,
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
    for item in summary.items().ok_or("invalid reasoning summary")? {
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
                id: None,
                data: None,
            },
        )
        .map_err(|_| "cannot normalize reasoning summary")?;
        scratch.push(b',');
    }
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
    scratch.push(b']');
    Ok(JsonView::from_validated(
        std::str::from_utf8(scratch).map_err(|_| "invalid reasoning JSON")?,
    ))
}

#[derive(Serialize)]
#[serde(untagged)]
pub(in crate::llm::text::protocol::openai_response::request) enum MessageOutput<'a> {
    Message {
        role: &'static str,
        content: &'a str,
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
pub(in crate::llm::text::protocol::openai_response::request) enum EncryptedOutput<'a, S> {
    Typed(ReasoningOutput<Summaries<'a, S>, &'a str>),
    View(ReasoningOutput<ViewSummaries<'a>, JsonView<&'a str>>),
}

#[derive(Serialize)]
pub(in crate::llm::text::protocol::openai_response::request) struct ReasoningOutput<T, V> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: V,
    summary: T,
    encrypted_content: V,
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
        (Some("summary"), _, Some(text), None)
            if is_nonempty_json_text(text) || text.as_str() == "\"\"" =>
        {
            Ok(("summary", None, text))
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

pub(in crate::llm::text::protocol::openai_response::request) fn encrypted_output<S: AsRef<str>>(
    value: &Message<S>,
) -> Result<Option<EncryptedOutput<'_, S>>, &'static str> {
    if value.reasoning_details.is_some() && value.role != Role::Assistant {
        return Err("OpenAI reasoning requires an assistant message");
    }
    let details = match &value.reasoning_details {
        None => return Ok(None),
        Some(Collection::Single(detail)) => std::slice::from_ref(detail),
        Some(Collection::Owned(details)) => details,
        Some(Collection::View(view)) => {
            let view = view.borrowed();
            let mut encrypted = None;
            for part in view.items().ok_or("expected reasoning array")? {
                let (_, id, data) = raw_detail(part)?;
                if let Some(id) = id
                    && encrypted.replace((id, data)).is_some()
                {
                    return Err("multiple encrypted reasoning details");
                }
            }
            let (id, encrypted_content) = encrypted.ok_or("missing encrypted reasoning")?;
            return Ok(Some(EncryptedOutput::View(ReasoningOutput {
                kind: "reasoning",
                id,
                summary: ViewSummaries(view),
                encrypted_content,
            })));
        }
    };
    let mut encrypted = None;
    for detail in details {
        match &detail.content {
            ReasoningDetailContent::Encrypted { data } if encrypted.is_none() => {
                encrypted = Some((detail, data))
            }
            ReasoningDetailContent::Summary { .. } => {}
            _ => return Err("unsupported reasoning history"),
        }
    }
    let (detail, data) = encrypted.ok_or("missing encrypted reasoning")?;
    if value.role != Role::Assistant
        || details
            .iter()
            .any(|detail| detail.format.as_ref().map(AsRef::as_ref) != Some("openai-responses-v1"))
        || data.as_ref().is_empty()
    {
        return Err("invalid OpenAI encrypted reasoning");
    }
    let id = detail
        .id
        .as_ref()
        .map(AsRef::as_ref)
        .filter(|id| !id.is_empty())
        .ok_or("missing reasoning item id")?;
    Ok(Some(EncryptedOutput::Typed(ReasoningOutput {
        kind: "reasoning",
        id,
        summary: Summaries(details),
        encrypted_content: data.as_ref(),
    })))
}

impl<'a, S: AsRef<str>> TryFrom<(&'a Message<S>, usize)> for MessageOutput<'a> {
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

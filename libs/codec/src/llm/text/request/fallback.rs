//! Shared parts of the tolerant path. A codec uses it when a request is valid for its
//! provider but falls outside the strict types that decode without allocating.

use super::encoder::{RequestEncodeError, TextRequestEncoder};
use crate::decoder::DecoderError;
use crate::encoder::EncoderStatus;
use crate::json::{ArrayProjection, JsonArgument, JsonToken, JsonView};
use crate::llm::text::component::*;
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::VecDeque;

type View<'a> = JsonView<&'a str>;

const EMPTY_OBJECT: &str = "{}";

/// Owned components decoded from one input value, returned one at a time.
#[derive(Debug, Default)]
pub(in crate::llm::text) struct Replay {
    waiting: VecDeque<TextRequestComponent>,
    current: Option<TextRequestComponent>,
}

impl Replay {
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    pub fn start(&mut self, components: Vec<TextRequestComponent>) -> TextRequestComponent<&str> {
        self.waiting = components.into();
        self.advance()
    }

    pub fn advance(&mut self) -> TextRequestComponent<&str> {
        self.current = self.waiting.pop_front();
        self.current
            .as_ref()
            .map_or(TextRequestComponent::Omitted, borrow_component)
    }
}

/// Serialized messages that one component expanded into, written one at a time.
#[derive(Debug, Default)]
pub(in crate::llm::text) struct Items {
    values: Vec<Box<RawValue>>,
    next: usize,
    active: bool,
}

impl Items {
    pub fn active(&self) -> bool {
        self.active
    }

    pub fn start(&mut self, values: Vec<Box<RawValue>>) {
        *self = Self {
            values,
            next: 0,
            active: true,
        };
    }

    pub fn write<F: Copy + PartialEq>(
        &mut self,
        request: &mut TextRequestEncoder<F>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        let mut written = 0;
        while let Some(value) = self.values.get(self.next) {
            match request.encode_message_item(value, &mut output[written..])? {
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.next += 1;
                }
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        }
        *self = Self::default();
        Ok(EncoderStatus::ComponentFinished { written })
    }
}

pub(in crate::llm::text) fn raw(
    value: &(impl Serialize + ?Sized),
) -> Result<Box<RawValue>, RequestEncodeError> {
    serde_json::value::to_raw_value(value).map_err(|_| RequestEncodeError::InvalidState)
}

/// Adds one provider tool after the caller's function declarations.
pub(in crate::llm::text) fn append_tool(
    tools: &impl Serialize,
    tool: &impl Serialize,
) -> Result<Vec<Box<RawValue>>, RequestEncodeError> {
    let declared = raw(tools)?;
    let mut all: Vec<Box<RawValue>> =
        serde_json::from_str(declared.get()).map_err(|_| RequestEncodeError::InvalidState)?;
    all.push(raw(tool)?);
    Ok(all)
}

/// Reads a present, non-null member.
pub(in crate::llm::text) fn member<'a>(view: View<'a>, name: &str) -> Option<View<'a>> {
    view.member(name).filter(|value| value.as_str() != "null")
}

pub(in crate::llm::text) fn string(view: View<'_>) -> Result<String, DecoderError> {
    serde_json::from_str(view.as_str()).map_err(|_| DecoderError::InvalidInput("expected text"))
}

pub(in crate::llm::text) fn text(
    view: View<'_>,
    name: &str,
) -> Result<Option<String>, DecoderError> {
    member(view, name).map(string).transpose()
}

pub(in crate::llm::text) fn required(
    view: View<'_>,
    name: &str,
    error: &'static str,
) -> Result<String, DecoderError> {
    text(view, name)?
        .filter(|text| !text.is_empty())
        .ok_or(DecoderError::InvalidInput(error))
}

pub(in crate::llm::text) fn items(view: View<'_>) -> Result<Vec<View<'_>>, DecoderError> {
    view.items()
        .map(Iterator::collect)
        .ok_or(DecoderError::InvalidInput("expected an array"))
}

pub(in crate::llm::text) fn number<T: serde::de::DeserializeOwned>(
    view: View<'_>,
) -> Result<T, DecoderError> {
    serde_json::from_str(view.as_str())
        .map_err(|_| DecoderError::InvalidInput("invalid number in request"))
}

pub(in crate::llm::text) fn owned(view: View<'_>) -> JsonView {
    JsonView::from_validated(view.as_str().to_owned())
}

/// Returns the key and JSON text of a top-level scalar.
pub(in crate::llm::text) fn scalar<'a>(token: &JsonToken<'a>) -> Option<(&'a str, String)> {
    Some(match *token {
        JsonToken::ValueString(Some(key), text) => (key, serde_json::to_string(text).ok()?),
        JsonToken::ValueNumber(Some(key), ref value) => (key, value.to_string()),
        JsonToken::ValueBoolean(Some(key), value) => (key, value.to_string()),
        JsonToken::ValueNull(Some(key)) => (key, "null".to_owned()),
        _ => return None,
    })
}

pub(in crate::llm::text) fn text_message(role: Role, text: String) -> TextRequestComponent {
    message(role, vec![ObjectMessage::Text { text }])
}

pub(in crate::llm::text) fn message(role: Role, parts: Vec<ObjectMessage>) -> TextRequestComponent {
    TextRequestComponent::Message(Message {
        role,
        content: content(parts),
        tool_calls: None,
        tool_call_id: None,
        reasoning: None,
        reasoning_content: None,
        reasoning_details: None,
    })
}

pub(in crate::llm::text) fn content(mut parts: Vec<ObjectMessage>) -> Option<Content> {
    match parts.as_slice() {
        [] => None,
        [ObjectMessage::Text { .. }] => match parts.pop() {
            Some(ObjectMessage::Text { text }) => Some(Content::Text(text)),
            _ => None,
        },
        _ => Some(Content::Array(parts)),
    }
}

pub(in crate::llm::text) fn tool_result(
    id: String,
    parts: Vec<ObjectMessage>,
) -> TextRequestComponent {
    TextRequestComponent::Message(Message {
        role: Role::Tool,
        content: Some(content(parts).unwrap_or(Content::Text(String::new()))),
        tool_calls: None,
        tool_call_id: Some(id),
        reasoning: None,
        reasoning_content: None,
        reasoning_details: None,
    })
}

pub(in crate::llm::text) fn call(id: String, name: String, arguments: JsonArgument) -> ToolCall {
    ToolCall {
        id,
        kind: ToolType::Function,
        function: FunctionCall { name, arguments },
    }
}

/// Builds the arguments of a tool whose input is free text.
pub(in crate::llm::text) fn free_text_arguments(text: &str) -> JsonArgument {
    JsonArgument::Text(serde_json::json!({ "input": text }).to_string())
}

/// Declares a tool whose input is free text as a function with one text parameter.
pub(in crate::llm::text) fn free_text_tool(
    name: String,
    description: Option<String>,
) -> ToolDefinition {
    function(
        name,
        description,
        Some(JsonView::from_validated(
            r#"{"type":"object","properties":{"input":{"type":"string"}},"required":["input"]}"#
                .to_owned(),
        )),
        None,
    )
}

pub(in crate::llm::text) fn function(
    name: String,
    description: Option<String>,
    parameters: Option<JsonView>,
    strict: Option<bool>,
) -> ToolDefinition {
    ToolDefinition {
        kind: ToolType::Function,
        function: FunctionDefinition {
            name,
            description,
            parameters,
            strict,
        },
    }
}

/// Reads the settings that OpenAI, Anthropic, and compatible APIs name alike. Settings
/// without a shared meaning become `Omitted`.
pub(in crate::llm::text) fn setting(
    name: &str,
    view: View<'_>,
) -> Result<TextRequestComponent, DecoderError> {
    if view.as_str() == "null" {
        return Ok(TextRequestComponent::Omitted);
    }
    Ok(TextRequestComponent::Setting(match name {
        "temperature" => Setting::Temperature(number(view)?),
        "seed" => Setting::Seed(number(view)?),
        "presence_penalty" => Setting::PresencePenalty(number(view)?),
        "frequency_penalty" => Setting::FrequencyPenalty(number(view)?),
        "logprobs" if view.as_str() == "true" => Setting::LogProbs { top: None },
        "top_logprobs" => Setting::LogProbs {
            top: Some(number(view)?),
        },
        "user" => Setting::User(string(view)?),
        "service_tier" => Setting::ServiceTier(string(view)?),
        "verbosity" => Setting::Verbosity(string(view)?),
        "metadata" => Setting::Metadata(owned(view)),
        "safety_identifier" => Setting::SafetyIdentifier(string(view)?),
        "prompt_cache_key" => Setting::PromptCacheKey(string(view)?),
        // The strict decoder reads these, so their value has the wrong type or range.
        "model"
        | "messages"
        | "input"
        | "max_tokens"
        | "max_completion_tokens"
        | "max_output_tokens"
        | "top_p"
        | "top_k"
        | "stop"
        | "stream"
        | "store"
        | "parallel_tool_calls"
        | "previous_response_id"
        | "reasoning_effort"
        | "response_format"
        | "reasoning"
        | "provider"
        | "thinking"
        | "cache_control"
        | "stop_sequences"
        | "conversation"
        | "include"
        | "text" => return Err(DecoderError::InvalidInput("invalid request setting")),
        _ => return Ok(TextRequestComponent::Omitted),
    }))
}

/// Accepts only text output. Other output kinds need an upstream with the same protocol.
pub(in crate::llm::text) fn require_text_output(view: View<'_>) -> Result<(), DecoderError> {
    for kind in items(view)? {
        if !string(kind)?.eq_ignore_ascii_case("text") {
            return Err(DecoderError::Unsupported("non-text output"));
        }
    }
    Ok(())
}

pub(in crate::llm::text) fn require_one_choice(view: View<'_>) -> Result<(), DecoderError> {
    if view.as_str() != "1" {
        return Err(DecoderError::Unsupported("multiple choices"));
    }
    Ok(())
}

pub(in crate::llm::text) fn image(url: String) -> Result<ObjectMessage, DecoderError> {
    let source = ImageSource::try_from(crate::llm::text::component::image::ChatImage {
        url: compallm_serde_rules::borrowed::Text(&url),
    })
    .map_err(DecoderError::InvalidInput)?;
    Ok(ObjectMessage::Image {
        source: match source {
            ImageSource::Url(_) => ImageSource::Url(url),
            ImageSource::Inline { mime_type, data } => ImageSource::Inline {
                mime_type: mime_type.map(str::to_owned),
                data: data.to_owned(),
            },
        },
    })
}

/// Reads a data URL. Bare base64 is accepted as a PDF, as OpenAI does.
pub(in crate::llm::text) fn inline_file(data: &str) -> FileSource {
    match data
        .strip_prefix("data:")
        .and_then(|data| data.split_once(";base64,"))
    {
        Some((mime_type, data)) => FileSource::Inline {
            mime_type: mime_type.to_owned(),
            data: data.to_owned(),
        },
        None => FileSource::Inline {
            mime_type: "application/pdf".to_owned(),
            data: data.to_owned(),
        },
    }
}

pub(in crate::llm::text) fn data_url(mime_type: &str, data: &str) -> String {
    format!("data:{mime_type};base64,{data}")
}

/// One message with every retained JSON view expanded.
#[derive(Debug)]
pub(in crate::llm::text) struct Plain {
    pub role: Role,
    pub parts: Vec<ObjectMessage>,
    pub calls: Vec<PlainCall>,
    pub result: Option<String>,
    pub reasoning: Vec<ReasoningDetail>,
}

#[derive(Debug)]
pub(in crate::llm::text) struct PlainCall {
    pub id: String,
    pub name: String,
    /// Always a JSON object.
    pub arguments: Box<RawValue>,
}

impl PlainCall {
    fn new(id: String, name: String, arguments: &str) -> Result<Self, RequestEncodeError> {
        let arguments = if arguments.trim().is_empty() {
            EMPTY_OBJECT.to_owned()
        } else if JsonView::parse_object(arguments).is_some() {
            arguments.to_owned()
        } else {
            serde_json::json!({ "input": arguments }).to_string()
        };
        if name.is_empty() {
            return Err(RequestEncodeError::InvalidState);
        }
        Ok(Self {
            id,
            name,
            arguments: RawValue::from_string(arguments)
                .map_err(|_| RequestEncodeError::InvalidState)?,
        })
    }

    fn from_view(projection: ArrayProjection, view: View<'_>) -> Result<Self, RequestEncodeError> {
        let native = projection == ArrayProjection::ToolUse;
        let function = view.member("function").unwrap_or(view);
        let arguments = function.member(if native { "input" } else { "arguments" });
        let arguments = match arguments {
            Some(view) if view.as_str().starts_with('"') => decoded(view)?,
            Some(view) => view.as_str().to_owned(),
            None => String::new(),
        };
        Self::new(
            view.member("id")
                .map(decoded)
                .transpose()?
                .unwrap_or_default(),
            function
                .member("name")
                .map(decoded)
                .transpose()?
                .unwrap_or_default(),
            &arguments,
        )
    }
}

fn decoded(view: View<'_>) -> Result<String, RequestEncodeError> {
    string(view).map_err(|_| RequestEncodeError::InvalidState)
}

fn own<T>(value: &T) -> String
where
    T: AsRef<str>,
{
    value.as_ref().to_owned()
}

impl<S: AsRef<str>> TryFrom<&Message<S>> for Plain {
    type Error = RequestEncodeError;

    fn try_from(value: &Message<S>) -> Result<Self, Self::Error> {
        let parts = match &value.content {
            None | Some(Content::Null) => Vec::new(),
            Some(Content::Text(text)) => vec![ObjectMessage::Text { text: own(text) }],
            Some(Content::Object(part)) => vec![own_part(part)],
            Some(Content::Array(parts)) => parts.iter().map(own_part).collect(),
            Some(Content::TextBlocksView(view)) => view
                .borrowed()
                .items()
                .into_iter()
                .flatten()
                .map(|block| {
                    Ok(ObjectMessage::Text {
                        text: decoded(
                            block
                                .member("text")
                                .ok_or(RequestEncodeError::InvalidState)?,
                        )?,
                    })
                })
                .collect::<Result<_, RequestEncodeError>>()?,
        };
        let typed_call = |call: &ToolCall<S>| {
            PlainCall::new(
                own(&call.id),
                own(&call.function.name),
                call.function.arguments.as_ref(),
            )
        };
        let calls = match &value.tool_calls {
            None => Vec::new(),
            Some(Collection::Single(call)) => vec![typed_call(call)?],
            Some(Collection::Owned(calls)) => {
                calls.iter().map(typed_call).collect::<Result<_, _>>()?
            }
            Some(Collection::View(view)) => view
                .borrowed()
                .items()
                .into_iter()
                .flatten()
                .map(|call| PlainCall::from_view(view.projection(), call))
                .collect::<Result<_, _>>()?,
        };
        let mut reasoning = match &value.reasoning_details {
            None => Vec::new(),
            Some(Collection::Single(detail)) => vec![own_detail(detail)],
            Some(Collection::Owned(details)) => details.iter().map(own_detail).collect(),
            Some(Collection::View(view)) => {
                // Serializing applies the view's projection, so every view reads alike.
                let source = raw(view)?;
                JsonView::from_validated(source.get())
                    .items()
                    .into_iter()
                    .flatten()
                    .filter_map(|detail| detail_from_view(detail).transpose())
                    .collect::<Result<_, _>>()?
            }
        };
        if reasoning.is_empty()
            && let Some(text) = value
                .reasoning_content
                .as_ref()
                .or(value.reasoning.as_ref())
        {
            reasoning.push(ReasoningDetail {
                content: ReasoningDetailContent::Text {
                    text: own(text),
                    signature: None,
                },
                id: None,
                format: None,
                index: None,
            });
        }
        Ok(Self {
            role: value.role,
            parts,
            calls,
            result: value.tool_call_id.as_ref().map(own),
            reasoning,
        })
    }
}

impl Plain {
    /// Joins the text parts, skipping other content.
    pub fn text(&self) -> String {
        let mut joined = String::new();
        for part in &self.parts {
            if let ObjectMessage::Text { text } = part {
                joined.push_str(text);
            }
        }
        joined
    }
}

pub(in crate::llm::text) fn detail_from_view(
    view: View<'_>,
) -> Result<Option<ReasoningDetail>, RequestEncodeError> {
    let read = |name| member(view, name).map(decoded).transpose();
    let content = if let Some(data) = read("data")? {
        ReasoningDetailContent::Encrypted { data }
    } else if let Some(summary) = read("summary")? {
        ReasoningDetailContent::Summary { summary }
    } else if let Some(text) = read("text")? {
        ReasoningDetailContent::Text {
            text,
            signature: read("signature")?,
        }
    } else {
        return Ok(None);
    };
    Ok(Some(ReasoningDetail {
        content,
        id: read("id")?,
        format: read("format")?,
        index: member(view, "index").and_then(|index| index.as_str().parse().ok()),
    }))
}

fn own_detail<S: AsRef<str>>(detail: &ReasoningDetail<S>) -> ReasoningDetail {
    let detail = borrow_detail(detail);
    detail.map_text(str::to_owned)
}

fn own_part<S: AsRef<str>>(part: &ObjectMessage<S>) -> ObjectMessage {
    borrow_part(part).map_text(str::to_owned)
}

fn borrow_part<S: AsRef<str>>(part: &ObjectMessage<S>) -> ObjectMessage<&str> {
    match part {
        ObjectMessage::Image { source } => ObjectMessage::Image {
            source: match source {
                ImageSource::Url(url) => ImageSource::Url(url.as_ref()),
                ImageSource::Inline { mime_type, data } => ImageSource::Inline {
                    mime_type: mime_type.as_ref().map(AsRef::as_ref),
                    data: data.as_ref(),
                },
            },
        },
        ObjectMessage::File { source, name } => ObjectMessage::File {
            source: match source {
                FileSource::Url(url) => FileSource::Url(url.as_ref()),
                FileSource::Inline { mime_type, data } => FileSource::Inline {
                    mime_type: mime_type.as_ref(),
                    data: data.as_ref(),
                },
                FileSource::Id(id) => FileSource::Id(id.as_ref()),
            },
            name: name.as_ref().map(AsRef::as_ref),
        },
        ObjectMessage::Audio { format, data } => ObjectMessage::Audio {
            format: format.as_ref(),
            data: data.as_ref(),
        },
        // Citations and log probabilities describe earlier output and are not model input.
        ObjectMessage::Text { text }
        | ObjectMessage::AnnotatedText { text, .. }
        | ObjectMessage::ScoredText { text, .. } => ObjectMessage::Text {
            text: text.as_ref(),
        },
    }
}

fn borrow_detail<S: AsRef<str>>(detail: &ReasoningDetail<S>) -> ReasoningDetail<&str> {
    ReasoningDetail {
        content: match &detail.content {
            ReasoningDetailContent::Summary { summary } => ReasoningDetailContent::Summary {
                summary: summary.as_ref(),
            },
            ReasoningDetailContent::Text { text, signature } => ReasoningDetailContent::Text {
                text: text.as_ref(),
                signature: signature.as_ref().map(AsRef::as_ref),
            },
            ReasoningDetailContent::Encrypted { data } => ReasoningDetailContent::Encrypted {
                data: data.as_ref(),
            },
        },
        id: detail.id.as_ref().map(AsRef::as_ref),
        format: detail.format.as_ref().map(AsRef::as_ref),
        index: detail.index,
    }
}

fn borrow_collection<'a, T, U>(
    values: &'a Collection<T, String>,
    borrow: impl Fn(&'a T) -> U,
) -> Collection<U, &'a str> {
    match values {
        Collection::Single(value) => Collection::Single(borrow(value)),
        Collection::Owned(values) => Collection::Owned(values.iter().map(borrow).collect()),
        Collection::View(view) => Collection::View(view.borrowed()),
    }
}

fn borrow_call(call: &ToolCall) -> ToolCall<&str> {
    ToolCall {
        id: &call.id,
        kind: call.kind,
        function: FunctionCall {
            name: &call.function.name,
            arguments: match &call.function.arguments {
                JsonArgument::Value(view) => JsonArgument::Value(view.borrowed()),
                JsonArgument::Text(text) => JsonArgument::Text(text),
            },
        },
    }
}

fn borrow_tool(tool: &ToolDefinition) -> ToolDefinition<&str> {
    ToolDefinition {
        kind: tool.kind,
        function: FunctionDefinition {
            name: &tool.function.name,
            description: tool.function.description.as_deref(),
            parameters: tool.function.parameters.as_ref().map(JsonView::borrowed),
            strict: tool.function.strict,
        },
    }
}

fn borrow_message(message: &Message) -> Message<&str> {
    Message {
        role: message.role,
        content: message.content.as_ref().map(|content| match content {
            Content::Null => Content::Null,
            Content::Text(text) => Content::Text(text.as_str()),
            Content::Object(part) => Content::Object(borrow_part(part)),
            Content::Array(parts) => Content::Array(parts.iter().map(borrow_part).collect()),
            Content::TextBlocksView(view) => Content::TextBlocksView(view.borrowed()),
        }),
        tool_calls: message
            .tool_calls
            .as_ref()
            .map(|calls| borrow_collection(calls, borrow_call)),
        tool_call_id: message.tool_call_id.as_deref(),
        reasoning: message.reasoning.as_deref(),
        reasoning_content: message.reasoning_content.as_deref(),
        reasoning_details: message
            .reasoning_details
            .as_ref()
            .map(|details| borrow_collection(details, borrow_detail)),
    }
}

fn borrow_setting(setting: &Setting) -> Setting<&str> {
    match setting {
        Setting::Temperature(value) => Setting::Temperature(*value),
        Setting::Seed(value) => Setting::Seed(*value),
        Setting::PresencePenalty(value) => Setting::PresencePenalty(*value),
        Setting::FrequencyPenalty(value) => Setting::FrequencyPenalty(*value),
        Setting::LogProbs { top } => Setting::LogProbs { top: *top },
        Setting::User(value) => Setting::User(value),
        Setting::ServiceTier(value) => Setting::ServiceTier(value),
        Setting::Verbosity(value) => Setting::Verbosity(value),
        Setting::Metadata(value) => Setting::Metadata(value.borrowed()),
        Setting::SafetyIdentifier(value) => Setting::SafetyIdentifier(value),
        Setting::PromptCacheKey(value) => Setting::PromptCacheKey(value),
        Setting::WebSearch(value) => Setting::WebSearch(WebSearch {
            context_size: value.context_size.as_deref(),
            location: value.location.as_ref().map(JsonView::borrowed),
        }),
    }
}

impl TextRequestComponent {
    /// Returns a component that reads its text from this one.
    pub fn borrowed(&self) -> TextRequestComponent<&str> {
        borrow_component(self)
    }
}

fn borrow_component(component: &TextRequestComponent) -> TextRequestComponent<&str> {
    use TextRequestComponent as C;
    match component {
        C::Model(value) => C::Model(value),
        C::Message(value) => C::Message(borrow_message(value)),
        C::Tools(tools) => C::Tools(borrow_collection(tools, borrow_tool)),
        C::ToolChoice(choice) => C::ToolChoice(match choice {
            ToolChoice::Auto => ToolChoice::Auto,
            ToolChoice::None => ToolChoice::None,
            ToolChoice::Required => ToolChoice::Required,
            ToolChoice::Function(name) => ToolChoice::Function(name),
        }),
        C::ParallelToolCalls(value) => C::ParallelToolCalls(*value),
        C::MaxTokens(value) => C::MaxTokens(*value),
        C::Reasoning(value) => C::Reasoning(*value),
        C::TopP(value) => C::TopP(*value),
        C::TopK(value) => C::TopK(*value),
        C::Stop(stop) => C::Stop(match stop {
            Stop::Null => Stop::Null,
            Stop::Text(text) => Stop::Text(text),
            Stop::Array(texts) => Stop::Array(texts.iter().map(String::as_str).collect()),
            Stop::ArrayView(view) => Stop::ArrayView(view.borrowed()),
        }),
        C::ResponseFormat(format) => C::ResponseFormat(match format {
            ResponseFormat::Text => ResponseFormat::Text,
            ResponseFormat::JsonObject => ResponseFormat::JsonObject,
            ResponseFormat::JsonSchema(schema) => ResponseFormat::JsonSchema(JsonSchema {
                name: &schema.name,
                description: schema.description.as_deref(),
                strict: schema.strict,
                schema: schema.schema.borrowed(),
            }),
        }),
        C::Provider(value) => C::Provider(*value),
        C::Stream(value) => C::Stream(*value),
        C::StreamOptions(value) => C::StreamOptions(*value),
        C::PreviousResponseId(value) => C::PreviousResponseId(value),
        C::PreviousCompletionId(value) => C::PreviousCompletionId(value),
        C::Store(value) => C::Store(*value),
        C::Include(value) => C::Include(value.borrowed()),
        C::ConversationId(value) => C::ConversationId(value),
        C::AnthropicCacheControl(value) => C::AnthropicCacheControl(*value),
        C::Setting(value) => C::Setting(borrow_setting(value)),
        C::Omitted => C::Omitted,
    }
}

/// One setting value as OpenAI writes it.
#[derive(Serialize)]
#[serde(untagged)]
pub(in crate::llm::text) enum SettingValue<'a> {
    Decimal(f64),
    Integer(i64),
    Count(u32),
    Flag(bool),
    Text(&'a str),
    Object(JsonView<&'a str>),
}

/// Returns the OpenAI field shared by Chat Completions and Responses. Each API also has
/// settings of its own, which their encoders write.
pub(in crate::llm::text) fn openai_setting<S: AsRef<str>>(
    setting: &Setting<S>,
) -> Option<(&'static str, SettingValue<'_>)> {
    use SettingValue as V;
    Some(match setting {
        Setting::Temperature(value) => ("temperature", V::Decimal(*value)),
        Setting::LogProbs { top: Some(top) } => ("top_logprobs", V::Count(*top)),
        Setting::User(value) => ("user", V::Text(value.as_ref())),
        Setting::ServiceTier(value) => ("service_tier", V::Text(value.as_ref())),
        Setting::Metadata(value) => ("metadata", V::Object(value.borrowed())),
        Setting::SafetyIdentifier(value) => ("safety_identifier", V::Text(value.as_ref())),
        Setting::PromptCacheKey(value) => ("prompt_cache_key", V::Text(value.as_ref())),
        _ => return None,
    })
}

pub(in crate::llm::text) fn own_search<S: AsRef<str>>(search: &WebSearch<S>) -> WebSearch {
    WebSearch {
        context_size: search.context_size.as_ref().map(own),
        location: search
            .location
            .as_ref()
            .map(|location| owned(location.borrowed())),
    }
}

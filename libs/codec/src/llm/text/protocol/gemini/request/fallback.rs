//! Reads and writes Gemini input outside the strict types. Both camelCase and snake_case
//! names are accepted, as in Google's own API. Settings without a shared meaning are
//! skipped; content that would be lost is rejected.

use super::super::parts::CALL_SIGNATURE;
use super::component::Calls;
use crate::decoder::DecoderError;
use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::*;
use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::fallback::*;
use serde::Serialize;
use serde_json::value::RawValue;

type View<'a> = JsonView<&'a str>;
type Components = Vec<TextRequestComponent>;

/// Reads a member by its camelCase name or the matching snake_case name.
fn either<'a>(view: View<'a>, camel: &str) -> Option<View<'a>> {
    member(view, camel).or_else(|| member(view, &snake_case(camel)))
}

fn snake_case(camel: &str) -> String {
    let mut snake = String::with_capacity(camel.len() + 4);
    for letter in camel.chars() {
        if letter.is_ascii_uppercase() {
            snake.push('_');
        }
        snake.push(letter.to_ascii_lowercase());
    }
    snake
}

/// Returns the camelCase spelling of a top-level field that may use snake_case.
pub(super) fn field_name(name: &str) -> &str {
    match name {
        "system_instruction" => "systemInstruction",
        "generation_config" => "generationConfig",
        "tool_config" => "toolConfig",
        "cached_content" => "cachedContent",
        name => name,
    }
}

pub(super) fn field(name: &str, view: View<'_>) -> Result<Components, DecoderError> {
    use TextRequestComponent as C;
    if view.as_str() == "null" {
        return Ok(Vec::new());
    }
    Ok(match field_name(name) {
        "systemInstruction" => {
            let parts = if view.as_str().starts_with('"') {
                vec![ObjectMessage::Text {
                    text: string(view)?,
                }]
            } else {
                instruction(view)?
            };
            if parts.is_empty() {
                Vec::new()
            } else {
                vec![message(Role::System, parts)]
            }
        }
        "generationConfig" => generation(view)?,
        "toolConfig" => either(view, "functionCallingConfig")
            .map(|config| choice(config).map(C::ToolChoice))
            .transpose()?
            .into_iter()
            .collect(),
        "tools" => tools(view)?,
        "cachedContent" => return Err(DecoderError::Unsupported("cached content")),
        _ => Vec::new(),
    })
}

fn instruction(view: View<'_>) -> Result<Vec<ObjectMessage>, DecoderError> {
    let parts = member(view, "parts").unwrap_or(view);
    let parts = if parts.as_str().starts_with('{') {
        vec![parts]
    } else {
        items(parts)?
    };
    parts
        .into_iter()
        .map(|part| {
            Ok(ObjectMessage::Text {
                text: text(part, "text")?
                    .ok_or(DecoderError::InvalidInput("expected instruction text"))?,
            })
        })
        .collect()
}

fn generation(view: View<'_>) -> Result<Components, DecoderError> {
    use TextRequestComponent as C;
    let mut components = Vec::new();
    if let Some(count) = either(view, "candidateCount") {
        require_one_choice(count)?;
    }
    if let Some(kinds) = either(view, "responseModalities") {
        require_text_output(kinds)?;
    }
    if let Some(thinking) = either(view, "thinkingConfig") {
        components.extend(reasoning(thinking)?.map(C::Reasoning));
    }
    if let Some(limit) = either(view, "maxOutputTokens") {
        components.push(C::MaxTokens(number(limit)?));
    }
    if let Some(value) = either(view, "topP") {
        components.push(C::TopP(number(value)?));
    }
    if let Some(value) = either(view, "topK") {
        // Google documents topK as an integer but accepts 40.0.
        components.push(C::TopK(number::<f64>(value)? as u32));
    }
    if let Some(stops) = either(view, "stopSequences") {
        let stops = items(stops)?
            .into_iter()
            .map(string)
            .collect::<Result<Vec<_>, _>>()?;
        if !stops.is_empty() {
            components.push(C::Stop(Stop::Array(stops)));
        }
    }
    for (camel, name) in [
        ("temperature", "temperature"),
        ("seed", "seed"),
        ("presencePenalty", "presence_penalty"),
        ("frequencyPenalty", "frequency_penalty"),
        ("responseLogprobs", "logprobs"),
        ("logprobs", "top_logprobs"),
    ] {
        if let Some(value) = either(view, camel) {
            components.push(setting(name, value)?);
        }
    }
    let json = either(view, "responseMimeType").map(string).transpose()?;
    let schema = either(view, "responseJsonSchema").or_else(|| either(view, "responseSchema"));
    match (json.as_deref(), schema) {
        (_, Some(schema)) => {
            components.push(C::ResponseFormat(ResponseFormat::JsonSchema(JsonSchema {
                name: "response".to_owned(),
                description: None,
                strict: None,
                schema: json_schema(schema)?,
            })))
        }
        (Some("application/json"), None) => {
            components.push(C::ResponseFormat(ResponseFormat::JsonObject));
        }
        (None | Some("text/plain"), None) => {}
        _ => return Err(DecoderError::Unsupported("response MIME type")),
    }
    Ok(components)
}

/// Google's own schema dialect writes type names in upper case. Other providers need the
/// JSON Schema spelling.
fn json_schema(view: View<'_>) -> Result<JsonView, DecoderError> {
    fn write(view: View<'_>, in_type: bool, output: &mut String) -> Option<()> {
        let source = view.as_str();
        if source.starts_with('{') {
            output.push('{');
            for (index, (key, value)) in view.members()?.enumerate() {
                if index != 0 {
                    output.push(',');
                }
                output.push_str(key.as_str());
                output.push(':');
                write(value, key.as_str() == "\"type\"", output)?;
            }
            output.push('}');
        } else if source.starts_with('[') {
            output.push('[');
            for (index, value) in view.items()?.enumerate() {
                if index != 0 {
                    output.push(',');
                }
                write(value, in_type, output)?;
            }
            output.push(']');
        } else if in_type
            && matches!(
                source,
                "\"OBJECT\""
                    | "\"ARRAY\""
                    | "\"STRING\""
                    | "\"NUMBER\""
                    | "\"INTEGER\""
                    | "\"BOOLEAN\""
                    | "\"NULL\""
            )
        {
            output.push_str(&source.to_ascii_lowercase());
        } else {
            output.push_str(source);
        }
        Some(())
    }
    let mut output = String::with_capacity(view.as_str().len());
    write(view, false, &mut output).ok_or(DecoderError::InvalidInput("invalid schema"))?;
    Ok(JsonView::from_validated(output))
}

fn reasoning(view: View<'_>) -> Result<Option<Reasoning>, DecoderError> {
    let effort = either(view, "thinkingLevel")
        .map(string)
        .transpose()?
        .map(|level| {
            Ok(match level.to_ascii_lowercase().as_str() {
                "minimal" => ReasoningEffort::Minimal,
                "low" => ReasoningEffort::Low,
                "medium" => ReasoningEffort::Medium,
                "high" => ReasoningEffort::High,
                "xhigh" => ReasoningEffort::XHigh,
                _ => return Err(DecoderError::InvalidInput("invalid thinking level")),
            })
        })
        .transpose()?;
    let budget = either(view, "thinkingBudget")
        .map(number::<i64>)
        .transpose()?;
    let (enabled, max_tokens) = match budget {
        _ if effort.is_some() => (None, None),
        Some(0) => (Some(false), None),
        Some(budget) if budget > 0 => (None, u32::try_from(budget).ok()),
        Some(_) => (Some(true), None),
        None => (None, None),
    };
    let result = Reasoning {
        enabled,
        effort,
        max_tokens,
        exclude: either(view, "includeThoughts").map(|include| include.as_str() != "true"),
        ..Reasoning::default()
    };
    Ok((result != Reasoning::default()).then_some(result))
}

fn choice(view: View<'_>) -> Result<ToolChoice, DecoderError> {
    let mut names = either(view, "allowedFunctionNames")
        .map(items)
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .map(string)
        .collect::<Result<Vec<_>, _>>()?;
    let mode = text(view, "mode")?.unwrap_or_default().to_ascii_uppercase();
    Ok(match mode.as_str() {
        "ANY" if names.len() == 1 => ToolChoice::Function(names.remove(0)),
        "ANY" => ToolChoice::Required,
        "NONE" => ToolChoice::None,
        "" | "AUTO" | "VALIDATED" | "MODE_UNSPECIFIED" => ToolChoice::Auto,
        _ => return Err(DecoderError::InvalidInput("invalid function calling mode")),
    })
}

/// Returns web search before the functions, so encoders can write both in one tool array.
fn tools(view: View<'_>) -> Result<Components, DecoderError> {
    let mut search = false;
    let mut functions = Vec::new();
    let groups = if view.as_str().starts_with('{') {
        vec![view]
    } else {
        items(view)?
    };
    for group in groups {
        for (key, value) in group
            .members()
            .ok_or(DecoderError::InvalidInput("expected a tool object"))?
        {
            match string(key)?.as_str() {
                "functionDeclarations" | "function_declarations" => {
                    for declaration in items(value)? {
                        functions.push(function(
                            required(declaration, "name", "missing function name")?,
                            text(declaration, "description")?,
                            either(declaration, "parametersJsonSchema")
                                .or_else(|| member(declaration, "parameters"))
                                .map(json_schema)
                                .transpose()?,
                            None,
                        ));
                    }
                }
                "googleSearch"
                | "google_search"
                | "googleSearchRetrieval"
                | "google_search_retrieval" => search = true,
                _ if value.as_str() == "null" => {}
                _ => return Err(DecoderError::Unsupported("provider tool")),
            }
        }
    }
    let mut components = Vec::new();
    if search {
        components.push(TextRequestComponent::Setting(Setting::WebSearch(
            WebSearch {
                context_size: None,
                location: None,
            },
        )));
    }
    if !functions.is_empty() {
        components.push(TextRequestComponent::Tools(Collection::Owned(functions)));
    }
    Ok(components)
}

pub(super) fn turn(view: View<'_>, known: &mut Calls) -> Result<Components, DecoderError> {
    let role = match text(view, "role")?.as_deref() {
        None | Some("user" | "function") => Role::User,
        Some("model") => Role::Assistant,
        _ => return Err(DecoderError::InvalidInput("invalid role")),
    };
    let parts = member(view, "parts").ok_or(DecoderError::InvalidInput("missing parts"))?;
    let parts = if parts.as_str().starts_with('{') {
        vec![parts]
    } else {
        items(parts)?
    };
    let mut components = Vec::new();
    let mut content = Vec::new();
    let mut calls = Vec::new();
    let mut thoughts: Option<(String, Option<String>)> = None;
    let mut signatures = Vec::new();
    for part in parts {
        let signature = either(part, "thoughtSignature").map(string).transpose()?;
        if let Some(value) = member(part, "text") {
            let text = string(value)?;
            if member(part, "thought").is_some_and(|thought| thought.as_str() == "true") {
                let (thought, signed) = thoughts.get_or_insert_default();
                thought.push_str(&text);
                *signed = signature.or(signed.take());
            } else {
                content.push(ObjectMessage::Text { text });
            }
        } else if let Some(value) = either(part, "functionCall") {
            let name = required(value, "name", "missing function name")?;
            let index = known
                .register(text(value, "id")?.as_deref(), &name)
                .map_err(DecoderError::InvalidInput)?;
            let id = known.id(index).to_owned();
            if let Some(data) = signature {
                signatures.push(ReasoningDetail {
                    content: ReasoningDetailContent::Encrypted { data },
                    id: Some(id.clone()),
                    format: Some(CALL_SIGNATURE.to_owned()),
                    index: u32::try_from(calls.len()).ok(),
                });
            }
            calls.push(call(
                id,
                name,
                match member(value, "args") {
                    Some(args) => JsonArgument::Value(owned(args)),
                    None => JsonArgument::Text(String::new()),
                },
            ));
        } else if let Some(value) = either(part, "functionResponse") {
            let name = required(value, "name", "missing function name")?;
            let id = known
                .result(text(value, "id")?.as_deref(), &name)
                .map_err(DecoderError::InvalidInput)?
                .to_owned();
            let mut output = vec![ObjectMessage::Text {
                text: member(value, "response")
                    .map_or_else(|| "{}".to_owned(), |response| response.as_str().to_owned()),
            }];
            for part in member(value, "parts")
                .map(items)
                .transpose()?
                .unwrap_or_default()
            {
                output.extend(media(part)?);
            }
            components.push(tool_result(id, output));
        } else if let Some(value) = either(part, "executableCode") {
            content.push(ObjectMessage::Text {
                text: format!("```\n{}\n```", text(value, "code")?.unwrap_or_default()),
            });
        } else if let Some(value) = either(part, "codeExecutionResult") {
            content.push(ObjectMessage::Text {
                text: text(value, "output")?.unwrap_or_default(),
            });
        } else if either(part, "toolCall").is_none() && either(part, "toolResponse").is_none() {
            // Google ran those two. Their effect is already in the model text.
            match media(part)? {
                Some(part) => content.push(part),
                None if signature.is_some() => {}
                None => return Err(DecoderError::Unsupported("Gemini part")),
            }
        }
    }
    if role == Role::User {
        if !calls.is_empty() || thoughts.is_some() {
            return Err(DecoderError::InvalidInput(
                "function calls and thoughts require the model role",
            ));
        }
        if !content.is_empty() {
            components.push(message(role, content));
        }
        return Ok(components);
    }
    let mut details = Vec::new();
    if let Some((text, signature)) = thoughts {
        details.push(ReasoningDetail {
            content: ReasoningDetailContent::Text { text, signature },
            id: None,
            format: Some("gemini".to_owned()),
            index: None,
        });
    }
    details.extend(signatures);
    let content = crate::llm::text::request::fallback::content(content);
    if content.is_some() || !calls.is_empty() || !details.is_empty() {
        components.push(TextRequestComponent::Message(Message {
            role,
            content,
            tool_calls: (!calls.is_empty()).then_some(Collection::Owned(calls)),
            tool_call_id: None,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: (!details.is_empty()).then_some(Collection::Owned(details)),
        }));
    }
    Ok(components)
}

fn media(part: View<'_>) -> Result<Option<ObjectMessage>, DecoderError> {
    if let Some(inline) = either(part, "inlineData") {
        let mime_type = either(inline, "mimeType")
            .map(string)
            .transpose()?
            .ok_or(DecoderError::InvalidInput("missing MIME type"))?;
        let data = required(inline, "data", "missing inline data")?;
        return Ok(Some(if mime_type.starts_with("image/") {
            ObjectMessage::Image {
                source: ImageSource::Inline {
                    mime_type: Some(mime_type),
                    data,
                },
            }
        } else if let Some(format) = mime_type.strip_prefix("audio/") {
            ObjectMessage::Audio {
                format: match format {
                    "mpeg" => "mp3",
                    "x-wav" | "wave" => "wav",
                    format => format,
                }
                .to_owned(),
                data,
            }
        } else if mime_type.starts_with("video/") {
            return Err(DecoderError::Unsupported("video input"));
        } else {
            ObjectMessage::File {
                source: FileSource::Inline { mime_type, data },
                name: either(inline, "displayName").map(string).transpose()?,
            }
        }));
    }
    if let Some(file) = either(part, "fileData") {
        let url = either(file, "fileUri")
            .map(string)
            .transpose()?
            .ok_or(DecoderError::InvalidInput("missing file URI"))?;
        let mime_type = either(file, "mimeType").map(string).transpose()?;
        return Ok(Some(
            if mime_type
                .as_deref()
                .is_some_and(|kind| kind.starts_with("image/"))
            {
                image(url)?
            } else {
                ObjectMessage::File {
                    source: FileSource::Url(url),
                    name: None,
                }
            },
        ));
    }
    Ok(None)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InlineData<'a> {
    mime_type: std::borrow::Cow<'a, str>,
    data: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileData<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    mime_type: Option<&'static str>,
    file_uri: &'a str,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct PartOutput<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thought: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inline_data: Option<InlineData<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_data: Option<FileData<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    function_call: Option<CallOutput<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    function_response: Option<ResultOutput<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thought_signature: Option<&'a str>,
}

#[derive(Serialize)]
struct CallOutput<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
    args: &'a RawValue,
}

#[derive(Serialize)]
struct ResultOutput<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
    response: Box<RawValue>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parts: Vec<PartOutput<'a>>,
}

fn mime_type_of(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    Some(
        match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "heic" => "image/heic",
            "pdf" => "application/pdf",
            _ => return None,
        },
    )
}

fn part_output(part: &ObjectMessage) -> Result<PartOutput<'_>, RequestEncodeError> {
    let inline = |mime_type: &str, data| InlineData {
        mime_type: mime_type.to_owned().into(),
        data,
    };
    let mut output = PartOutput::default();
    match part {
        ObjectMessage::Text { text } => output.text = Some(text),
        ObjectMessage::Image {
            source:
                ImageSource::Inline {
                    mime_type: Some(mime_type),
                    data,
                },
        }
        | ObjectMessage::File {
            source: FileSource::Inline { mime_type, data },
            ..
        } => output.inline_data = Some(inline(mime_type, data)),
        ObjectMessage::Audio { format, data } => {
            output.inline_data = Some(inline(&format!("audio/{format}"), data));
        }
        ObjectMessage::Image {
            source: ImageSource::Url(url),
        }
        | ObjectMessage::File {
            source: FileSource::Url(url) | FileSource::Id(url),
            ..
        } => {
            output.file_data = Some(FileData {
                mime_type: mime_type_of(url),
                file_uri: url,
            });
        }
        _ => return Err(RequestEncodeError::InvalidState),
    }
    Ok(output)
}

/// Whether the strict types can write this user turn. Other turns report their own errors
/// before writing.
pub(super) fn is_strict<S>(message: &Message<S>) -> bool {
    let parts = match &message.content {
        Some(Content::Array(parts)) => parts.as_slice(),
        Some(Content::Object(part)) => std::slice::from_ref(part),
        _ => return true,
    };
    parts.iter().all(|part| {
        matches!(
            part,
            ObjectMessage::Text { .. }
                | ObjectMessage::Image {
                    source: ImageSource::Inline {
                        mime_type: Some(_),
                        ..
                    },
                }
        )
    })
}

/// Stands in for a signature that another provider could not supply. Google documents this
/// value for conversations that move to Gemini from another model.
const SIGNATURE_PLACEHOLDER: &str = "c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=";

/// Whether the model checks thought signatures, which began with Gemini 3.
pub(super) fn needs_signature(model: &str) -> bool {
    let name = model.rsplit('/').next().unwrap_or(model);
    let Some(version) = name.strip_prefix("gemini-") else {
        return false;
    };
    // Aliases such as `gemini-flash-latest` follow the newest release.
    version.ends_with("-latest")
        || version
            .split(['.', '-'])
            .next()
            .and_then(|major| major.parse::<u32>().ok())
            .is_some_and(|major| major >= 3)
}

/// Whether the turn has tool calls and the first one has no signature.
pub(super) fn is_unsigned<S: AsRef<str>>(message: &Message<S>) -> bool {
    let signs_first = |detail: &ReasoningDetail<S>| {
        detail
            .format
            .as_ref()
            .is_some_and(|format| format.as_ref() == CALL_SIGNATURE)
            && detail.index == Some(0)
    };
    message.role == Role::Assistant
        && message.tool_calls.is_some()
        && match &message.reasoning_details {
            None => true,
            Some(Collection::Single(detail)) => !signs_first(detail),
            Some(Collection::Owned(details)) => !details.iter().any(signs_first),
            // The fallback reads these and keeps any signature it finds.
            Some(Collection::View(_)) => true,
        }
}

/// Writes one turn, dropping reasoning from other providers. Returns nothing when no content
/// is left.
pub(super) fn output_turn<S: AsRef<str>>(
    source: &Message<S>,
    unsigned: bool,
) -> Result<Vec<Box<RawValue>>, RequestEncodeError> {
    #[derive(Serialize)]
    struct Turn<'a> {
        role: &'static str,
        parts: Vec<PartOutput<'a>>,
    }
    let plain = Plain::try_from(source)?;
    let mut parts = Vec::new();
    for detail in &plain.reasoning {
        if detail.format.as_deref() == Some("gemini")
            && let ReasoningDetailContent::Text { text, signature } = &detail.content
        {
            parts.push(PartOutput {
                text: Some(text),
                thought: Some(true),
                thought_signature: signature.as_deref(),
                ..PartOutput::default()
            });
        }
    }
    for part in &plain.parts {
        parts.push(part_output(part)?);
    }
    for (index, call) in plain.calls.iter().enumerate() {
        let signature = plain.reasoning.iter().find(|detail| {
            detail.format.as_deref() == Some(CALL_SIGNATURE)
                && detail.index.is_some_and(|at| at as usize == index)
        });
        if signature.is_some_and(|detail| {
            detail.id.as_deref() != (!call.id.is_empty()).then_some(call.id.as_str())
        }) {
            return Err(RequestEncodeError::InvalidState);
        }
        parts.push(PartOutput {
            function_call: Some(CallOutput {
                name: &call.name,
                id: Calls::native_id(&call.id),
                args: &call.arguments,
            }),
            thought_signature: signature
                .and_then(|detail| match &detail.content {
                    ReasoningDetailContent::Encrypted { data } => Some(data.as_str()),
                    _ => None,
                })
                .or((unsigned && index == 0).then_some(SIGNATURE_PLACEHOLDER)),
            ..PartOutput::default()
        });
    }
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![raw(&Turn {
        role: if plain.role == Role::Assistant {
            "model"
        } else {
            "user"
        },
        parts,
    })?])
}

/// Writes a tool result and returns the index of the call it answers. Gemini accepts only
/// objects, so other text is placed under `content`.
pub(super) fn output_result<S: AsRef<str>>(
    source: &Message<S>,
    calls: &Calls,
) -> Result<(Box<RawValue>, usize), RequestEncodeError> {
    let plain = Plain::try_from(source)?;
    let (index, name, id) = plain
        .result
        .as_deref()
        .and_then(|id| calls.resolve(id).ok())
        .ok_or(RequestEncodeError::InvalidState)?;
    let text = plain.text();
    let response = match JsonView::parse_object(&text) {
        Some(view) => raw(&view)?,
        None => raw(&serde_json::json!({ "content": text }))?,
    };
    let parts = plain
        .parts
        .iter()
        .filter(|part| !matches!(part, ObjectMessage::Text { .. }))
        .map(part_output)
        .collect::<Result<_, _>>()?;
    let value = raw(&PartOutput {
        function_response: Some(ResultOutput {
            name,
            id,
            response,
            parts,
        }),
        ..PartOutput::default()
    })?;
    Ok((value, index))
}

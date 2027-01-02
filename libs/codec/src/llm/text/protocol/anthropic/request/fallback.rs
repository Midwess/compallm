//! Reads and writes Messages input outside the strict types. Settings without a shared
//! meaning are skipped; content that would be lost is rejected.

use super::component::Native;
use crate::decoder::DecoderError;
use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::*;
use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::fallback::*;
use serde::Serialize;
use serde_json::value::RawValue;

type View<'a> = JsonView<&'a str>;
type Components = Vec<TextRequestComponent>;

pub(super) fn field(name: &str, view: View<'_>) -> Result<Components, DecoderError> {
    use TextRequestComponent as C;
    if view.as_str() == "null" {
        return Ok(Vec::new());
    }
    Ok(match name {
        "tools" => tools(view)?,
        "system" if view.as_str().starts_with('"') => {
            vec![text_message(Role::System, string(view)?)]
        }
        "system" => system(view)?,
        "metadata" => text(view, "user_id")?
            .map(|user| C::Setting(Setting::User(user)))
            .into_iter()
            .collect(),
        "output_config" => {
            let mut components = Vec::new();
            if let Some(effort) = text(view, "effort")? {
                components.push(C::Reasoning(Reasoning {
                    effort: Some(match effort.as_str() {
                        "low" => ReasoningEffort::Low,
                        "medium" => ReasoningEffort::Medium,
                        "high" => ReasoningEffort::High,
                        "xhigh" => ReasoningEffort::XHigh,
                        "max" => ReasoningEffort::Max,
                        _ => return Err(DecoderError::InvalidInput("invalid reasoning effort")),
                    }),
                    ..Reasoning::default()
                }));
            }
            if let Some(format) = member(view, "format") {
                components.push(C::ResponseFormat(ResponseFormat::JsonSchema(JsonSchema {
                    name: "response".to_owned(),
                    description: None,
                    strict: Some(true),
                    schema: member(format, "schema")
                        .map(owned)
                        .ok_or(DecoderError::InvalidInput("missing schema"))?,
                })));
            }
            components
        }
        "mcp_servers" if !items(view)?.is_empty() => {
            return Err(DecoderError::Unsupported("MCP servers"));
        }
        "tool_choice" => return Err(DecoderError::InvalidInput("invalid tool choice")),
        // The service tiers share a name with OpenAI's but not their values.
        "service_tier" => Vec::new(),
        _ => vec![setting(name, view)?],
    })
}

/// Returns web search before the functions, so encoders can write both in one tool array.
fn tools(view: View<'_>) -> Result<Components, DecoderError> {
    let mut search = None;
    let mut functions = Vec::new();
    for tool in items(view)? {
        match text(tool, "type")?.as_deref() {
            None | Some("custom") => functions.push(function(
                required(tool, "name", "missing tool name")?,
                text(tool, "description")?,
                member(tool, "input_schema").map(owned),
                member(tool, "strict").map(|value| value.as_str() == "true"),
            )),
            Some(kind) if kind.starts_with("web_search") => {
                search = Some(WebSearch {
                    context_size: None,
                    location: member(tool, "user_location").map(owned),
                });
            }
            _ => return Err(DecoderError::Unsupported("provider tool")),
        }
    }
    let mut components = Vec::new();
    components
        .extend(search.map(|search| TextRequestComponent::Setting(Setting::WebSearch(search))));
    if !functions.is_empty() {
        components.push(TextRequestComponent::Tools(Collection::Owned(functions)));
    }
    Ok(components)
}

pub(super) fn system(view: View<'_>) -> Result<Components, DecoderError> {
    let mut parts = Vec::new();
    for block in items(view)? {
        parts.push(ObjectMessage::Text {
            text: text(block, "text")?.ok_or(DecoderError::InvalidInput("expected system text"))?,
        });
    }
    Ok(vec![message(Role::System, parts)])
}

pub(super) fn turn(view: View<'_>) -> Result<Components, DecoderError> {
    let role = match required(view, "role", "missing role")?.as_str() {
        "system" => Role::System,
        "user" => Role::User,
        "assistant" => Role::Assistant,
        _ => return Err(DecoderError::InvalidInput("invalid role")),
    };
    let content = member(view, "content").ok_or(DecoderError::InvalidInput("missing content"))?;
    if content.as_str().starts_with('"') {
        return Ok(vec![text_message(role, string(content)?)]);
    }
    // Chat and Gemini expect results directly after the calls, before other user content.
    let mut components = Vec::new();
    let mut parts = Vec::new();
    let mut calls = Vec::new();
    let mut reasoning = Vec::new();
    for block in items(content)? {
        match required(block, "type", "missing content block type")?.as_str() {
            "tool_use" => calls.push(call(
                required(block, "id", "missing tool use ID")?,
                required(block, "name", "missing tool name")?,
                match member(block, "input") {
                    Some(input) => JsonArgument::Value(owned(input)),
                    None => JsonArgument::Text(String::new()),
                },
            )),
            "tool_result" => {
                let mut output = Vec::new();
                match member(block, "content") {
                    None => {}
                    Some(content) if content.as_str().starts_with('"') => {
                        output.push(ObjectMessage::Text {
                            text: string(content)?,
                        });
                    }
                    Some(content) => {
                        for block in items(content)? {
                            read_content(block, &mut output)?;
                        }
                    }
                }
                components.push(tool_result(
                    required(block, "tool_use_id", "missing tool result ID")?,
                    output,
                ));
            }
            "thinking" => reasoning.push(thinking(ReasoningDetailContent::Text {
                text: text(block, "thinking")?.unwrap_or_default(),
                signature: text(block, "signature")?,
            })),
            "redacted_thinking" => reasoning.push(thinking(ReasoningDetailContent::Encrypted {
                data: required(block, "data", "missing redacted thinking")?,
            })),
            // Anthropic ran these. Their effect is already in the assistant text.
            "server_tool_use"
            | "web_search_tool_result"
            | "web_fetch_tool_result"
            | "code_execution_tool_result"
            | "bash_code_execution_tool_result"
            | "text_editor_code_execution_tool_result"
            | "tool_search_tool_result"
            | "mcp_tool_use"
            | "mcp_tool_result"
            | "fallback" => {}
            _ => read_content(block, &mut parts)?,
        }
    }
    if role == Role::Assistant {
        let text = crate::llm::text::request::fallback::content(merge_text(parts));
        if text.is_some() || !calls.is_empty() || !reasoning.is_empty() {
            components.push(TextRequestComponent::Message(Message {
                role,
                content: text,
                tool_calls: (!calls.is_empty()).then_some(Collection::Owned(calls)),
                tool_call_id: None,
                reasoning: None,
                reasoning_content: None,
                reasoning_details: (!reasoning.is_empty()).then_some(Collection::Owned(reasoning)),
            }));
        }
    } else if !calls.is_empty() || !reasoning.is_empty() {
        return Err(DecoderError::InvalidInput(
            "tool calls and thinking require an assistant message",
        ));
    } else if !parts.is_empty() {
        components.push(message(role, parts));
    }
    Ok(components)
}

fn thinking(content: ReasoningDetailContent) -> ReasoningDetail {
    ReasoningDetail {
        content,
        id: None,
        format: Some("anthropic-claude-v1".to_owned()),
        index: None,
    }
}

/// Citations and hosted tools split one answer into several text blocks. Joins them again.
fn merge_text(parts: Vec<ObjectMessage>) -> Vec<ObjectMessage> {
    let mut merged: Vec<ObjectMessage> = Vec::with_capacity(parts.len());
    for part in parts {
        match (merged.last_mut(), part) {
            (Some(ObjectMessage::Text { text }), ObjectMessage::Text { text: next }) => {
                text.push_str(&next);
            }
            (_, part) => merged.push(part),
        }
    }
    merged
}

fn read_content(block: View<'_>, parts: &mut Vec<ObjectMessage>) -> Result<(), DecoderError> {
    match required(block, "type", "missing content block type")?.as_str() {
        "text" => parts.push(ObjectMessage::Text {
            text: text(block, "text")?.unwrap_or_default(),
        }),
        "image" => {
            let source = member(block, "source")
                .ok_or(DecoderError::InvalidInput("missing image source"))?;
            parts.push(
                match required(source, "type", "missing image source type")?.as_str() {
                    "base64" => ObjectMessage::Image {
                        source: ImageSource::Inline {
                            mime_type: Some(required(source, "media_type", "missing image type")?),
                            data: required(source, "data", "missing image data")?,
                        },
                    },
                    "url" => image(required(source, "url", "missing image URL")?)?,
                    _ => {
                        return Err(DecoderError::Unsupported(
                            "image file ID without a shared file store",
                        ));
                    }
                },
            );
        }
        "document" => {
            let source = member(block, "source")
                .ok_or(DecoderError::InvalidInput("missing document source"))?;
            let source = match required(source, "type", "missing document source type")?.as_str() {
                "base64" => FileSource::Inline {
                    mime_type: required(source, "media_type", "missing document type")?,
                    data: required(source, "data", "missing document data")?,
                },
                "url" => FileSource::Url(required(source, "url", "missing document URL")?),
                "file" => FileSource::Id(required(source, "file_id", "missing document ID")?),
                "text" => {
                    parts.push(ObjectMessage::Text {
                        text: required(source, "data", "missing document text")?,
                    });
                    return Ok(());
                }
                "content" => {
                    let content = member(source, "content")
                        .ok_or(DecoderError::InvalidInput("missing document content"))?;
                    if content.as_str().starts_with('"') {
                        parts.push(ObjectMessage::Text {
                            text: string(content)?,
                        });
                    } else {
                        for block in items(content)? {
                            read_content(block, parts)?;
                        }
                    }
                    return Ok(());
                }
                _ => return Err(DecoderError::Unsupported("document source")),
            };
            parts.push(ObjectMessage::File {
                source,
                name: text(block, "title")?,
            });
        }
        "search_result" => {
            let mut found = format!(
                "{}\n{}",
                text(block, "title")?.unwrap_or_default(),
                text(block, "source")?.unwrap_or_default()
            );
            for block in member(block, "content")
                .map(items)
                .transpose()?
                .unwrap_or_default()
            {
                if let Some(text) = text(block, "text")? {
                    found.push('\n');
                    found.push_str(&text);
                }
            }
            parts.push(ObjectMessage::Text { text: found });
        }
        _ => return Err(DecoderError::Unsupported("Anthropic content block")),
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block<'a> {
    Text {
        text: &'a str,
    },
    Image {
        source: Source<'a>,
    },
    Document {
        source: Source<'a>,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<&'a str>,
    },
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
        input: &'a RawValue,
    },
    ToolResult {
        tool_use_id: &'a str,
        content: Vec<Block<'a>>,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Source<'a> {
    Url { url: &'a str },
    Base64 { media_type: &'a str, data: &'a str },
    File { file_id: &'a str },
}

/// Anthropic rejects empty text blocks, so they are left out.
fn blocks(parts: &[ObjectMessage]) -> Result<Vec<Block<'_>>, RequestEncodeError> {
    let mut blocks = Vec::with_capacity(parts.len());
    for part in parts {
        blocks.push(match part {
            ObjectMessage::Text { text } if text.is_empty() => continue,
            ObjectMessage::Text { text } => Block::Text { text },
            ObjectMessage::Image { source } => Block::Image {
                source: match source {
                    ImageSource::Url(url) => Source::Url { url },
                    ImageSource::Inline {
                        mime_type: Some(media_type),
                        data,
                    } => Source::Base64 { media_type, data },
                    ImageSource::Inline { .. } => return Err(RequestEncodeError::InvalidState),
                },
            },
            ObjectMessage::File { source, name } => Block::Document {
                source: match source {
                    FileSource::Url(url) => Source::Url { url },
                    FileSource::Inline { mime_type, data } => Source::Base64 {
                        media_type: mime_type,
                        data,
                    },
                    FileSource::Id(file_id) => Source::File { file_id },
                },
                title: name.as_deref(),
            },
            _ => return Err(RequestEncodeError::InvalidState),
        });
    }
    Ok(blocks)
}

/// Whether the strict types can write this message.
pub(super) fn is_strict<S: AsRef<str>>(message: &Message<S>) -> bool {
    let parts = match &message.content {
        Some(Content::Array(parts)) => parts.as_slice(),
        Some(Content::Object(part)) => std::slice::from_ref(part),
        _ => &[],
    };
    let calls = match &message.tool_calls {
        Some(Collection::Single(call)) => std::slice::from_ref(call),
        Some(Collection::Owned(calls)) => calls,
        Some(Collection::View(view)) => {
            if view.projection() != crate::json::ArrayProjection::ToolUse
                && !view
                    .borrowed()
                    .items()
                    .is_some_and(|mut calls| calls.all(has_object_arguments))
            {
                return false;
            }
            &[]
        }
        None => &[],
    };
    let reasoning = match &message.reasoning_details {
        Some(Collection::Single(detail)) => std::slice::from_ref(detail),
        Some(Collection::Owned(details)) => details,
        Some(Collection::View(view)) => {
            if view.projection() != crate::json::ArrayProjection::Thinking
                && !view
                    .borrowed()
                    .items()
                    .is_some_and(|mut details| details.all(is_anthropic_detail))
            {
                return false;
            }
            &[]
        }
        None => &[],
    };
    message.reasoning.is_none()
        && message.reasoning_content.is_none()
        && parts.iter().all(|part| {
            matches!(
                part,
                ObjectMessage::Text { .. } | ObjectMessage::Image { .. }
            )
        })
        && calls.iter().all(|call| {
            call.function
                .arguments
                .as_ref()
                .trim_start()
                .starts_with('{')
        })
        && reasoning.iter().all(is_anthropic_reasoning)
}

/// Accepts an object, or an object encoded as text.
fn has_object_arguments(call: View<'_>) -> bool {
    call.member("function")
        .and_then(|function| function.member("arguments"))
        .is_some_and(|arguments| {
            let source = arguments.as_str();
            source
                .strip_prefix('"')
                .unwrap_or(source)
                .trim_start()
                .starts_with('{')
        })
}

fn is_anthropic_detail(detail: View<'_>) -> bool {
    let format = detail.member("format").map(|format| {
        let mut name = [0; 24];
        format
            .decode_string(&mut name)
            .is_ok_and(|name| name == "anthropic-claude-v1")
    });
    detail.member("id").is_none()
        && match format {
            Some(known) => known,
            None => detail.member("index").is_none(),
        }
        && (detail.member("signature").is_some() || detail.member("data").is_some())
}

fn is_anthropic_reasoning<S: AsRef<str>>(detail: &ReasoningDetail<S>) -> bool {
    Native::valid_reasoning_metadata(
        detail.format.as_ref().map(AsRef::as_ref),
        detail.id.is_some(),
        detail.index,
    ) && match &detail.content {
        ReasoningDetailContent::Text { signature, .. } => signature.is_some(),
        ReasoningDetailContent::Encrypted { .. } => true,
        ReasoningDetailContent::Summary { .. } => false,
    }
}

/// Writes one turn, dropping reasoning that Anthropic did not sign. Returns nothing when no
/// content is left.
pub(super) fn output_turn<S: AsRef<str>>(
    source: &Message<S>,
) -> Result<Vec<Box<RawValue>>, RequestEncodeError> {
    #[derive(Serialize)]
    struct Turn<'a> {
        role: &'static str,
        content: Vec<Block<'a>>,
    }
    let plain = Plain::try_from(source)?;
    let mut content = Vec::new();
    for detail in plain.reasoning.iter().filter(|d| is_anthropic_reasoning(d)) {
        content.push(match &detail.content {
            ReasoningDetailContent::Text {
                text,
                signature: Some(signature),
            } => Block::Thinking {
                thinking: text,
                signature,
            },
            ReasoningDetailContent::Encrypted { data } => Block::RedactedThinking { data },
            _ => continue,
        });
    }
    content.extend(blocks(&plain.parts)?);
    for call in &plain.calls {
        content.push(Block::ToolUse {
            id: &call.id,
            name: &call.name,
            input: &call.arguments,
        });
    }
    if content.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![raw(&Turn {
        role: if plain.role == Role::Assistant {
            "assistant"
        } else {
            "user"
        },
        content,
    })?])
}

pub(super) fn output_result<S: AsRef<str>>(
    source: &Message<S>,
) -> Result<Box<RawValue>, RequestEncodeError> {
    let plain = Plain::try_from(source)?;
    raw(&Block::ToolResult {
        tool_use_id: plain
            .result
            .as_deref()
            .filter(|id| !id.is_empty())
            .ok_or(RequestEncodeError::InvalidState)?,
        content: blocks(&plain.parts)?,
    })
}

#[derive(Serialize)]
pub(super) struct WebSearchTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_uses: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_location: Option<Location<'a>>,
}

#[derive(Serialize)]
struct Location<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    city: Option<View<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<View<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    country: Option<View<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timezone: Option<View<'a>>,
}

impl<'a> From<&'a WebSearch> for WebSearchTool<'a> {
    fn from(search: &'a WebSearch) -> Self {
        Self {
            kind: "web_search_20250305",
            name: "web_search",
            max_uses: match search.context_size.as_deref() {
                Some("low") => Some(1),
                Some("medium") => Some(5),
                Some("high") => Some(10),
                _ => None,
            },
            user_location: search.location.as_ref().map(|location| {
                let location = location.borrowed();
                Location {
                    kind: "approximate",
                    city: member(location, "city"),
                    region: member(location, "region"),
                    country: member(location, "country"),
                    timezone: member(location, "timezone"),
                }
            }),
        }
    }
}

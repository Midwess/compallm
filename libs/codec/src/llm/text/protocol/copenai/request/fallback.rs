//! Reads Chat Completions input outside the strict types. Settings without a shared meaning
//! are skipped; content that would be lost is rejected.

use crate::decoder::DecoderError;
use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::*;
use crate::llm::text::request::fallback::*;

type View<'a> = JsonView<&'a str>;
type Components = Vec<TextRequestComponent>;

pub(super) fn field(name: &str, view: View<'_>) -> Result<Components, DecoderError> {
    use TextRequestComponent as C;
    if view.as_str() == "null" {
        return Ok(Vec::new());
    }
    Ok(vec![match name {
        "tools" => C::Tools(Collection::Owned(
            items(view)?
                .into_iter()
                .map(tool)
                .collect::<Result<_, _>>()?,
        )),
        "functions" => C::Tools(Collection::Owned(
            items(view)?
                .into_iter()
                .map(declaration)
                .collect::<Result<_, _>>()?,
        )),
        "tool_choice" | "function_call" => C::ToolChoice(choice(view)?),
        "n" => {
            require_one_choice(view)?;
            C::Omitted
        }
        "store" if matches!(view.as_str(), "true" | "false") => C::Store(view.as_str() == "true"),
        "modalities" => {
            require_text_output(view)?;
            C::Omitted
        }
        "web_search_options" => {
            let location = member(view, "user_location");
            C::Setting(Setting::WebSearch(WebSearch {
                context_size: text(view, "search_context_size")?,
                location: location
                    .and_then(|location| member(location, "approximate"))
                    .or(location)
                    .map(owned),
            }))
        }
        "stream_options" => C::StreamOptions(Some(StreamOptions {
            include_usage: member(view, "include_usage").map(|value| value.as_str() == "true"),
        })),
        _ => setting(name, view)?,
    }])
}

fn declaration(view: View<'_>) -> Result<ToolDefinition, DecoderError> {
    Ok(function(
        required(view, "name", "missing function name")?,
        text(view, "description")?,
        member(view, "parameters").map(owned),
        member(view, "strict").map(|value| value.as_str() == "true"),
    ))
}

fn tool(view: View<'_>) -> Result<ToolDefinition, DecoderError> {
    match text(view, "type")?.as_deref() {
        Some("function") => declaration(
            member(view, "function")
                .ok_or(DecoderError::InvalidInput("missing function definition"))?,
        ),
        Some("custom") => {
            let custom = member(view, "custom")
                .ok_or(DecoderError::InvalidInput("missing custom tool definition"))?;
            Ok(free_text_tool(
                required(custom, "name", "missing tool name")?,
                text(custom, "description")?,
            ))
        }
        _ => Err(DecoderError::Unsupported("provider tool")),
    }
}

fn choice(view: View<'_>) -> Result<ToolChoice, DecoderError> {
    if view.as_str().starts_with('"') {
        return mode(&string(view)?);
    }
    match text(view, "type")?.as_deref() {
        Some(kind @ ("function" | "custom")) => Ok(ToolChoice::Function(required(
            member(view, kind).unwrap_or(view),
            "name",
            "missing tool name",
        )?)),
        Some("allowed_tools") => mode(&required(
            member(view, "allowed_tools").unwrap_or(view),
            "mode",
            "missing tool mode",
        )?),
        None => Ok(ToolChoice::Function(required(
            view,
            "name",
            "missing function name",
        )?)),
        _ => Err(DecoderError::Unsupported("provider tool choice")),
    }
}

fn mode(name: &str) -> Result<ToolChoice, DecoderError> {
    Ok(match name {
        "auto" => ToolChoice::Auto,
        "none" => ToolChoice::None,
        "required" => ToolChoice::Required,
        _ => return Err(DecoderError::InvalidInput("invalid tool choice")),
    })
}

pub(super) fn message(view: View<'_>) -> Result<Components, DecoderError> {
    let role = match required(view, "role", "missing role")?.as_str() {
        "system" => Role::System,
        "developer" => Role::Developer,
        "user" => Role::User,
        "assistant" => Role::Assistant,
        "tool" | "function" => Role::Tool,
        _ => return Err(DecoderError::InvalidInput("invalid role")),
    };
    let mut parts = match member(view, "content") {
        None => Vec::new(),
        Some(content) if content.as_str().starts_with('"') => vec![ObjectMessage::Text {
            text: string(content)?,
        }],
        Some(content) if content.as_str().starts_with('{') => vec![part(content)?],
        Some(content) => items(content)?
            .into_iter()
            .map(part)
            .collect::<Result<_, _>>()?,
    };
    if role == Role::Tool {
        let id = match text(view, "tool_call_id")?.filter(|id| !id.is_empty()) {
            Some(id) => id,
            None => legacy_id(&required(view, "name", "missing tool call ID")?),
        };
        return Ok(vec![tool_result(id, parts)]);
    }
    if role != Role::Assistant {
        if parts.is_empty() {
            return Err(DecoderError::InvalidInput("missing message content"));
        }
        return Ok(vec![crate::llm::text::request::fallback::message(
            role, parts,
        )]);
    }
    if parts.is_empty()
        && let Some(refusal) = text(view, "refusal")?
    {
        parts.push(ObjectMessage::Text { text: refusal });
    }
    let mut calls = Vec::new();
    if let Some(view) = member(view, "tool_calls") {
        for call in items(view)? {
            calls.push(tool_call(call)?);
        }
    }
    if let Some(view) = member(view, "function_call") {
        let name = required(view, "name", "missing function name")?;
        calls.push(call(
            legacy_id(&name),
            name,
            JsonArgument::Text(text(view, "arguments")?.unwrap_or_default()),
        ));
    }
    let details = member(view, "reasoning_details")
        .map(items)
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .filter_map(|detail| detail_from_view(detail).transpose())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| DecoderError::InvalidInput("invalid reasoning detail"))?;
    let message = Message {
        role,
        content: content(parts),
        tool_calls: (!calls.is_empty()).then_some(Collection::Owned(calls)),
        tool_call_id: None,
        reasoning: text(view, "reasoning")?,
        reasoning_content: text(view, "reasoning_content")?,
        reasoning_details: (!details.is_empty()).then_some(Collection::Owned(details)),
    };
    if message.content.is_none()
        && message.tool_calls.is_none()
        && message.reasoning.is_none()
        && message.reasoning_content.is_none()
        && message.reasoning_details.is_none()
    {
        return Err(DecoderError::InvalidInput("empty assistant message"));
    }
    Ok(vec![TextRequestComponent::Message(message)])
}

/// The older function API pairs calls and results by function name.
fn legacy_id(name: &str) -> String {
    format!("call_{name}")
}

fn tool_call(view: View<'_>) -> Result<ToolCall, DecoderError> {
    let id = required(view, "id", "missing tool call ID")?;
    if let Some(custom) = member(view, "custom") {
        return Ok(call(
            id,
            required(custom, "name", "missing tool name")?,
            free_text_arguments(&text(custom, "input")?.unwrap_or_default()),
        ));
    }
    let function = member(view, "function")
        .ok_or(DecoderError::InvalidInput("missing function in tool call"))?;
    let arguments = match member(function, "arguments") {
        Some(view) if view.as_str().starts_with('"') => JsonArgument::Text(string(view)?),
        Some(view) => JsonArgument::Value(owned(view)),
        None => JsonArgument::Text(String::new()),
    };
    Ok(call(
        id,
        required(function, "name", "missing function name")?,
        arguments,
    ))
}

fn part(view: View<'_>) -> Result<ObjectMessage, DecoderError> {
    match required(view, "type", "missing content part type")?.as_str() {
        "text" => Ok(ObjectMessage::Text {
            text: text(view, "text")?.unwrap_or_default(),
        }),
        "refusal" => Ok(ObjectMessage::Text {
            text: text(view, "refusal")?.unwrap_or_default(),
        }),
        "image_url" => {
            let source =
                member(view, "image_url").ok_or(DecoderError::InvalidInput("missing image URL"))?;
            image(if source.as_str().starts_with('"') {
                string(source)?
            } else {
                required(source, "url", "missing image URL")?
            })
        }
        "input_audio" => {
            let audio = member(view, "input_audio")
                .ok_or(DecoderError::InvalidInput("missing input audio"))?;
            Ok(ObjectMessage::Audio {
                format: required(audio, "format", "missing audio format")?,
                data: required(audio, "data", "missing audio data")?,
            })
        }
        "file" => {
            let file = member(view, "file").ok_or(DecoderError::InvalidInput("missing file"))?;
            let source = match text(file, "file_data")? {
                Some(data) => inline_file(&data),
                None => FileSource::Id(required(file, "file_id", "missing file source")?),
            };
            Ok(ObjectMessage::File {
                source,
                name: text(file, "filename")?,
            })
        }
        _ => Err(DecoderError::Unsupported("Chat content part")),
    }
}

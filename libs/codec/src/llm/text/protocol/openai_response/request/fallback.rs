//! Reads and writes Responses input outside the strict types. Settings without a shared
//! meaning are skipped; content that would be lost is rejected.

use super::component::MessageOutput;
use crate::decoder::DecoderError;
use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::image::ImageUrl;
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
        "tool_choice" if view.as_str().starts_with('{') => vec![C::ToolChoice(choice(view)?)],
        "instructions" if view.as_str().starts_with('"') => {
            vec![text_message(Role::System, string(view)?)]
        }
        "instructions" => {
            let mut messages = Vec::new();
            for item in items(view)? {
                messages.extend(self::item(item)?);
            }
            messages
        }
        "text" => {
            let mut components = Vec::new();
            if let Some(format) = member(view, "format") {
                components.push(C::ResponseFormat(response_format(format)?));
            }
            if let Some(verbosity) = text(view, "verbosity")? {
                components.push(C::Setting(Setting::Verbosity(verbosity)));
            }
            components
        }
        "reasoning" => {
            let effort = text(view, "effort")?
                .map(|effort| {
                    super::component::EffortWire::parse(&effort)
                        .ok_or(DecoderError::InvalidInput("invalid reasoning effort"))
                })
                .transpose()?;
            let display = member(view, "summary").map(|_| ReasoningDisplay::Summarized);
            if effort.is_none() && display.is_none() {
                return Ok(Vec::new());
            }
            vec![C::Reasoning(Reasoning {
                effort,
                display,
                ..Reasoning::default()
            })]
        }
        // Chat and Gemini need a separate switch for the same feature.
        "top_logprobs" if view.as_str() == "0" => Vec::new(),
        "top_logprobs" => vec![
            C::Setting(Setting::LogProbs { top: None }),
            setting(name, view)?,
        ],
        "prompt" => return Err(DecoderError::Unsupported("stored prompt")),
        "background" if view.as_str() == "true" => {
            return Err(DecoderError::Unsupported("background responses"));
        }
        _ => vec![setting(name, view)?],
    })
}

fn response_format(view: View<'_>) -> Result<ResponseFormat, DecoderError> {
    Ok(
        match required(view, "type", "missing response format")?.as_str() {
            "text" => ResponseFormat::Text,
            "json_object" => ResponseFormat::JsonObject,
            "json_schema" => ResponseFormat::JsonSchema(JsonSchema {
                name: required(view, "name", "missing schema name")?,
                description: text(view, "description")?,
                strict: member(view, "strict").map(|value| value.as_str() == "true"),
                schema: member(view, "schema")
                    .map(owned)
                    .ok_or(DecoderError::InvalidInput("missing schema"))?,
            }),
            _ => return Err(DecoderError::Unsupported("response format")),
        },
    )
}

/// Returns web search before the functions, so encoders can write both in one tool array.
fn tools(view: View<'_>) -> Result<Components, DecoderError> {
    let mut search = None;
    let mut functions = Vec::new();
    for tool in items(view)? {
        read_tool(tool, &mut search, &mut functions)?;
    }
    let mut components = Vec::new();
    components
        .extend(search.map(|search| TextRequestComponent::Setting(Setting::WebSearch(search))));
    if !functions.is_empty() {
        components.push(TextRequestComponent::Tools(Collection::Owned(functions)));
    }
    Ok(components)
}

fn read_tool(
    view: View<'_>,
    search: &mut Option<WebSearch>,
    functions: &mut Vec<ToolDefinition>,
) -> Result<(), DecoderError> {
    match required(view, "type", "missing tool type")?.as_str() {
        "function" => functions.push(function(
            required(view, "name", "missing function name")?,
            text(view, "description")?,
            member(view, "parameters").map(owned),
            member(view, "strict").map(|value| value.as_str() == "true"),
        )),
        "custom" => functions.push(free_text_tool(
            required(view, "name", "missing tool name")?,
            text(view, "description")?,
        )),
        "namespace" => {
            for tool in member(view, "tools")
                .map(items)
                .transpose()?
                .unwrap_or_default()
            {
                read_tool(tool, search, functions)?;
            }
        }
        kind if kind.starts_with("web_search") => {
            *search = Some(WebSearch {
                context_size: text(view, "search_context_size")?,
                location: member(view, "user_location").map(owned),
            });
        }
        // LiteLLM omits these when the upstream cannot run them.
        "image_generation"
        | "local_shell"
        | "shell"
        | "computer"
        | "computer_use"
        | "computer_use_preview" => {}
        _ => return Err(DecoderError::Unsupported("provider tool")),
    }
    Ok(())
}

fn choice(view: View<'_>) -> Result<ToolChoice, DecoderError> {
    Ok(match text(view, "type")?.as_deref() {
        Some("function" | "custom") => {
            ToolChoice::Function(required(view, "name", "missing tool name")?)
        }
        Some("allowed_tools") => match text(view, "mode")?.as_deref() {
            Some("required") => ToolChoice::Required,
            _ => ToolChoice::Auto,
        },
        Some(kind) if kind.starts_with("web_search") => ToolChoice::Required,
        _ => return Err(DecoderError::Unsupported("provider tool choice")),
    })
}

pub(super) fn item(view: View<'_>) -> Result<Components, DecoderError> {
    let kind = text(view, "type")?;
    Ok(match kind.as_deref().unwrap_or("message") {
        "message" => {
            let role = match required(view, "role", "missing role")?.as_str() {
                "system" => Role::System,
                "developer" => Role::Developer,
                "user" => Role::User,
                "assistant" => Role::Assistant,
                _ => return Err(DecoderError::InvalidInput("invalid role")),
            };
            let parts = parts(
                member(view, "content").ok_or(DecoderError::InvalidInput("missing content"))?,
            )?;
            if parts.is_empty() {
                return Ok(Vec::new());
            }
            vec![message(role, parts)]
        }
        "function_call" => vec![assistant_call(call(
            required(view, "call_id", "missing call ID")?,
            required(view, "name", "missing function name")?,
            JsonArgument::Text(text(view, "arguments")?.unwrap_or_default()),
        ))],
        "custom_tool_call" => vec![assistant_call(call(
            required(view, "call_id", "missing call ID")?,
            required(view, "name", "missing tool name")?,
            free_text_arguments(&text(view, "input")?.unwrap_or_default()),
        ))],
        "function_call_output" | "custom_tool_call_output" => vec![tool_result(
            required(view, "call_id", "missing call ID")?,
            member(view, "output")
                .map(parts)
                .transpose()?
                .unwrap_or_default(),
        )],
        "reasoning" => reasoning(view)?,
        "web_search_call" => {
            let query = member(view, "action")
                .map(|action| text(action, "query"))
                .transpose()?
                .flatten();
            query
                .map(|query| text_message(Role::Assistant, format!("Searched the web: {query}")))
                .into_iter()
                .collect()
        }
        _ => return Err(DecoderError::Unsupported("Responses input item")),
    })
}

fn assistant_call(call: ToolCall) -> TextRequestComponent {
    TextRequestComponent::Message(Message {
        role: Role::Assistant,
        content: None,
        tool_calls: Some(Collection::Single(call)),
        tool_call_id: None,
        reasoning: None,
        reasoning_content: None,
        reasoning_details: None,
    })
}

fn reasoning(view: View<'_>) -> Result<Components, DecoderError> {
    const FORMAT: &str = "openai-responses-v1";
    let id = text(view, "id")?.filter(|id| !id.is_empty());
    let mut details = Vec::new();
    for (field, summary) in [("summary", true), ("content", false)] {
        for part in member(view, field)
            .map(items)
            .transpose()?
            .unwrap_or_default()
        {
            let text = text(part, "text")?.unwrap_or_default();
            details.push(ReasoningDetail {
                content: if summary {
                    ReasoningDetailContent::Summary { summary: text }
                } else {
                    ReasoningDetailContent::Text {
                        text,
                        signature: None,
                    }
                },
                id: id.clone(),
                format: Some(FORMAT.to_owned()),
                index: None,
            });
        }
    }
    if let Some(data) = text(view, "encrypted_content")?.filter(|data| !data.is_empty()) {
        details.push(ReasoningDetail {
            content: ReasoningDetailContent::Encrypted { data },
            id,
            format: Some(FORMAT.to_owned()),
            index: None,
        });
    }
    if details.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![TextRequestComponent::Message(Message {
        role: Role::Assistant,
        content: None,
        tool_calls: None,
        tool_call_id: None,
        reasoning: None,
        reasoning_content: None,
        reasoning_details: Some(Collection::Owned(details)),
    })])
}

fn parts(view: View<'_>) -> Result<Vec<ObjectMessage>, DecoderError> {
    if view.as_str().starts_with('"') {
        return Ok(vec![ObjectMessage::Text {
            text: string(view)?,
        }]);
    }
    items(view)?.into_iter().map(part).collect()
}

fn part(view: View<'_>) -> Result<ObjectMessage, DecoderError> {
    match required(view, "type", "missing content part type")?.as_str() {
        "input_text" | "output_text" | "text" => Ok(ObjectMessage::Text {
            text: text(view, "text")?.unwrap_or_default(),
        }),
        "refusal" => Ok(ObjectMessage::Text {
            text: text(view, "refusal")?.unwrap_or_default(),
        }),
        "input_image" => image(text(view, "image_url")?.ok_or(DecoderError::Unsupported(
            "image file ID without a shared file store",
        ))?),
        "input_file" => {
            let source = if let Some(data) = text(view, "file_data")? {
                inline_file(&data)
            } else if let Some(url) = text(view, "file_url")? {
                FileSource::Url(url)
            } else {
                FileSource::Id(required(view, "file_id", "missing file source")?)
            };
            Ok(ObjectMessage::File {
                source,
                name: text(view, "filename")?,
            })
        }
        "input_audio" => {
            let audio = member(view, "input_audio").unwrap_or(view);
            Ok(ObjectMessage::Audio {
                format: required(audio, "format", "missing audio format")?,
                data: required(audio, "data", "missing audio data")?,
            })
        }
        _ => Err(DecoderError::Unsupported("Responses content part")),
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum PartOutput<'a> {
    InputText {
        text: &'a str,
    },
    OutputText {
        text: &'a str,
    },
    InputImage {
        image_url: ImageUrl<'a, String>,
    },
    InputFile {
        #[serde(skip_serializing_if = "Option::is_none")]
        filename: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        file_data: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        file_url: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        file_id: Option<&'a str>,
    },
}

impl<'a> PartOutput<'a> {
    fn new(part: &'a ObjectMessage, role: Role) -> Result<Self, RequestEncodeError> {
        Ok(match part {
            ObjectMessage::Text { text } if role == Role::Assistant => Self::OutputText { text },
            ObjectMessage::Text { text } => Self::InputText { text },
            ObjectMessage::Image { source } => Self::InputImage {
                image_url: ImageUrl(source),
            },
            ObjectMessage::File { source, name } => {
                let (mut file_data, mut file_url, mut file_id) = (None, None, None);
                match source {
                    FileSource::Inline { mime_type, data } => {
                        file_data = Some(data_url(mime_type, data));
                    }
                    FileSource::Url(url) => file_url = Some(url.as_str()),
                    FileSource::Id(id) => file_id = Some(id.as_str()),
                }
                Self::InputFile {
                    // OpenAI requires a name for inline data.
                    filename: name
                        .as_deref()
                        .or(file_data.is_some().then_some("document.pdf")),
                    file_data,
                    file_url,
                    file_id,
                }
            }
            _ => return Err(RequestEncodeError::InvalidState),
        })
    }
}

/// Writes one message as the input items it needs, dropping reasoning from other providers.
pub(super) fn output_items<S: AsRef<str>>(
    source: &Message<S>,
) -> Result<Vec<Box<RawValue>>, RequestEncodeError> {
    #[derive(Serialize)]
    struct MessageItem<'a> {
        role: &'static str,
        content: Vec<PartOutput<'a>>,
    }
    #[derive(Serialize)]
    struct CallItem<'a> {
        #[serde(rename = "type")]
        kind: &'static str,
        call_id: &'a str,
        name: &'a str,
        arguments: &'a str,
    }
    #[derive(Serialize)]
    struct ResultItem<'a> {
        #[serde(rename = "type")]
        kind: &'static str,
        call_id: &'a str,
        output: ResultContent<'a>,
    }
    #[derive(Serialize)]
    #[serde(untagged)]
    enum ResultContent<'a> {
        Text(String),
        Parts(Vec<PartOutput<'a>>),
    }

    let plain = Plain::try_from(source)?;
    let parts = || {
        plain
            .parts
            .iter()
            .map(|part| PartOutput::new(part, plain.role))
            .collect::<Result<Vec<_>, _>>()
    };
    let mut values = Vec::new();
    if let Ok(Some(reasoning)) = MessageOutput::reasoning_output(source) {
        values.push(raw(&reasoning)?);
    }
    if plain.role == Role::Tool {
        let text_only = plain
            .parts
            .iter()
            .all(|part| matches!(part, ObjectMessage::Text { .. }));
        values.push(raw(&ResultItem {
            kind: "function_call_output",
            call_id: plain
                .result
                .as_deref()
                .filter(|id| !id.is_empty())
                .ok_or(RequestEncodeError::InvalidState)?,
            output: if text_only {
                ResultContent::Text(plain.text())
            } else {
                ResultContent::Parts(parts()?)
            },
        })?);
        return Ok(values);
    }
    if !plain.parts.is_empty() {
        values.push(raw(&MessageItem {
            role: match plain.role {
                Role::System => "system",
                Role::Developer => "developer",
                Role::Assistant => "assistant",
                _ => "user",
            },
            content: parts()?,
        })?);
    }
    for call in &plain.calls {
        values.push(raw(&CallItem {
            kind: "function_call",
            call_id: &call.id,
            name: &call.name,
            arguments: call.arguments.get(),
        })?);
    }
    Ok(values)
}

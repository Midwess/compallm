use crate::json::JsonView;
use serde::ser::{Error, SerializeSeq};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[derive(Debug)]
pub(in crate::llm::text::protocol::anthropic::request) struct HistoryScratch {
    calls: Vec<u8>,
    reasoning: Vec<u8>,
}

impl Default for HistoryScratch {
    fn default() -> Self {
        Self {
            calls: vec![0; 4096],
            reasoning: vec![0; 4096],
        }
    }
}

#[derive(Deserialize)]
struct AnthropicBlock<'a> {
    #[serde(rename = "type", borrow)]
    kind: &'a RawValue,
    id: Option<&'a RawValue>,
    name: Option<&'a RawValue>,
    input: Option<&'a RawValue>,
    thinking: Option<&'a RawValue>,
    signature: Option<&'a RawValue>,
    data: Option<&'a RawValue>,
}

#[derive(Serialize)]
struct Call<'a> {
    id: &'a RawValue,
    #[serde(rename = "type")]
    kind: &'static str,
    function: Function<'a>,
}

#[derive(Serialize)]
struct Function<'a> {
    name: &'a RawValue,
    arguments: &'a str,
}

#[derive(Serialize)]
#[serde(tag = "type")]
enum Detail<'a> {
    #[serde(rename = "reasoning.text")]
    Thinking {
        text: &'a RawValue,
        signature: &'a RawValue,
        format: &'static str,
    },
    #[serde(rename = "reasoning.encrypted")]
    Redacted {
        data: &'a RawValue,
        format: &'static str,
    },
}

fn append(out: &mut Vec<u8>, value: &impl Serialize) -> Result<(), &'static str> {
    out.push(if out.is_empty() { b'[' } else { b',' });
    serde_json::to_writer(out, value).map_err(|_| "failed to normalize Anthropic history")
}

impl HistoryScratch {
    pub(super) fn user_text(
        &mut self,
        source: JsonView<&str>,
    ) -> Result<JsonView<&str>, &'static str> {
        let out = &mut self.calls;
        out.clear();
        out.push(b'[');
        for block in source.items().ok_or("expected Anthropic content array")? {
            let (_, kind) = block
                .members()
                .and_then(|mut fields| {
                    fields.find(|(key, _)| {
                        key.decode_string(&mut [0; 4])
                            .is_ok_and(|key| key == "type")
                    })
                })
                .ok_or("missing Anthropic block type")?;
            if kind
                .decode_string(&mut [0; 16])
                .map_err(|_| "invalid Anthropic block type")?
                != "text"
            {
                continue;
            }
            if out.len() != 1 {
                out.push(b',');
            }
            #[cfg(feature = "copy-profile")]
            crate::json::copy_profile::record_normalized_input(block.as_str().len());
            out.extend_from_slice(block.as_str().as_bytes());
        }
        out.push(b']');
        view(out).ok_or("invalid Anthropic text block array")
    }

    pub(in crate::llm::text::protocol::anthropic::request) fn tools(
        &mut self,
        source: JsonView<&str>,
    ) -> Result<JsonView<&str>, &'static str> {
        super::tools::normalize_tools(source, &mut self.calls)
            .map_err(|_| "failed to normalize Anthropic tool declarations")?;
        self.calls().ok_or("missing normalized tool array")
    }

    pub(in crate::llm::text::protocol::anthropic::request) fn normalize(
        &mut self,
        source: JsonView<&str>,
        calls: bool,
        reasoning: bool,
    ) -> Result<(), &'static str> {
        self.calls.clear();
        self.reasoning.clear();
        for item in source.items().ok_or("expected Anthropic content array")? {
            let block: AnthropicBlock<'_> = serde_json::from_str(item.as_str())
                .map_err(|_| "invalid Anthropic history block")?;
            let mut kind = [0; 24];
            let kind = compallm_serde_rules::string::decode(block.kind.get().as_bytes(), &mut kind)
                .map_err(|_| "invalid Anthropic block type")?;
            #[cfg(feature = "copy-profile")]
            crate::json::copy_profile::record_normalized_input(match kind {
                "tool_use" if calls => [block.id, block.name, block.input]
                    .into_iter()
                    .flatten()
                    .map(|value| value.get().len())
                    .sum(),
                "thinking" if reasoning => [block.thinking, block.signature]
                    .into_iter()
                    .flatten()
                    .map(|value| value.get().len())
                    .sum(),
                "redacted_thinking" if reasoning => block.data.map_or(0, |value| value.get().len()),
                _ => 0,
            });
            match kind {
                "tool_use" if calls => append(
                    &mut self.calls,
                    &Call {
                        kind: "function",
                        id: block.id.ok_or("missing tool use ID")?,
                        function: Function {
                            name: block.name.ok_or("missing tool name")?,
                            arguments: block.input.ok_or("missing tool input")?.get(),
                        },
                    },
                )?,
                "thinking" if reasoning => append(
                    &mut self.reasoning,
                    &Detail::Thinking {
                        text: block.thinking.ok_or("missing thinking text")?,
                        signature: block.signature.ok_or("missing signature")?,
                        format: "anthropic-claude-v1",
                    },
                )?,
                "redacted_thinking" if reasoning => append(
                    &mut self.reasoning,
                    &Detail::Redacted {
                        data: block.data.ok_or("missing redacted thinking")?,
                        format: "anthropic-claude-v1",
                    },
                )?,
                _ => {}
            }
        }
        for out in [&mut self.calls, &mut self.reasoning] {
            if !out.is_empty() {
                out.push(b']');
            }
        }
        Ok(())
    }

    pub(super) fn calls(&self) -> Option<JsonView<&str>> {
        view(&self.calls)
    }
    pub(super) fn reasoning(&self) -> Option<JsonView<&str>> {
        view(&self.reasoning)
    }
}

fn view(bytes: &[u8]) -> Option<JsonView<&str>> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.is_empty()).then(|| JsonView::from_validated(text))
}

#[derive(Deserialize)]
struct CallInput<'a> {
    #[serde(borrow)]
    id: &'a RawValue,
    function: FunctionInput<'a>,
}

#[derive(Deserialize)]
struct FunctionInput<'a> {
    #[serde(borrow)]
    name: &'a RawValue,
    arguments: &'a RawValue,
}

#[derive(Deserialize)]
struct DetailInput<'a> {
    #[serde(rename = "type", borrow)]
    kind: &'a RawValue,
    text: Option<&'a RawValue>,
    signature: Option<&'a RawValue>,
    data: Option<&'a RawValue>,
    format: Option<&'a str>,
    id: Option<&'a RawValue>,
    index: Option<u32>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Native<'a> {
    ToolUse {
        id: &'a RawValue,
        name: &'a RawValue,
        input: &'a RawValue,
    },
    Thinking {
        thinking: &'a RawValue,
        signature: &'a RawValue,
    },
    RedactedThinking {
        data: &'a RawValue,
    },
}

pub(super) fn write_calls<S: SerializeSeq>(
    seq: &mut S,
    view: JsonView<&str>,
) -> Result<(), S::Error> {
    for item in view
        .items()
        .ok_or_else(|| S::Error::custom("expected tool call array"))?
    {
        let call: CallInput<'_> = serde_json::from_str(item.as_str()).map_err(S::Error::custom)?;
        let raw = call.function.arguments.get();
        let mut stack = [0; 4096];
        let mut spill = Vec::new();
        let input = if raw.starts_with('"') {
            let scratch = if raw.len() <= stack.len() {
                &mut stack[..]
            } else {
                spill.resize(raw.len(), 0);
                &mut spill[..]
            };
            compallm_serde_rules::string::decode(raw.as_bytes(), scratch)
                .map_err(S::Error::custom)?
        } else {
            raw
        };
        let input: &RawValue = serde_json::from_str(input).map_err(S::Error::custom)?;
        if !input.get().starts_with('{') {
            return Err(S::Error::custom("expected tool input object"));
        }
        seq.serialize_element(&Native::ToolUse {
            id: call.id,
            name: call.function.name,
            input,
        })?;
    }
    Ok(())
}

pub(super) fn write_reasoning<S: SerializeSeq>(
    seq: &mut S,
    view: JsonView<&str>,
) -> Result<(), S::Error> {
    for item in view
        .items()
        .ok_or_else(|| S::Error::custom("expected reasoning array"))?
    {
        let detail: DetailInput<'_> =
            serde_json::from_str(item.as_str()).map_err(S::Error::custom)?;
        if detail.id.is_some()
            || detail.index.is_some()
            || detail
                .format
                .is_some_and(|format| format != "anthropic-claude-v1")
        {
            return Err(S::Error::custom("unsupported thinking metadata"));
        }
        let block = match (
            detail.kind.get(),
            detail.text,
            detail.signature,
            detail.data,
        ) {
            ("\"reasoning.text\"" | "\"text\"", Some(thinking), Some(signature), None) => {
                Native::Thinking {
                    thinking,
                    signature,
                }
            }
            ("\"reasoning.encrypted\"" | "\"encrypted\"", None, None, Some(data)) => {
                Native::RedactedThinking { data }
            }
            _ => return Err(S::Error::custom("unsupported thinking block")),
        };
        seq.serialize_element(&block)?;
    }
    Ok(())
}

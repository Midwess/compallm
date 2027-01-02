use crate::json::JsonView;
use serde::ser::{Error, SerializeSeq};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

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
pub(in crate::llm::text::protocol::anthropic) enum Native<'a> {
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

impl Native<'_> {
    pub(in crate::llm::text::protocol::anthropic) fn valid_reasoning_metadata(
        format: Option<&str>,
        has_id: bool,
        index: Option<u32>,
    ) -> bool {
        !has_id
            && match format {
                Some("anthropic-claude-v1") => true,
                None => index.is_none(),
                Some(_) => false,
            }
    }

    pub(in crate::llm::text::protocol::anthropic) fn write_calls<S: SerializeSeq>(
        seq: &mut S,
        view: JsonView<&str>,
    ) -> Result<(), S::Error> {
        for item in view
            .items()
            .ok_or_else(|| S::Error::custom("expected tool call array"))?
        {
            if view.projection() == crate::json::ArrayProjection::ToolUse {
                seq.serialize_element(&item)?;
                continue;
            }
            let call: CallInput<'_> =
                serde_json::from_str(item.as_str()).map_err(S::Error::custom)?;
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

    pub(in crate::llm::text::protocol::anthropic) fn write_reasoning<S: SerializeSeq>(
        seq: &mut S,
        view: JsonView<&str>,
    ) -> Result<(), S::Error> {
        for item in view
            .items()
            .ok_or_else(|| S::Error::custom("expected reasoning array"))?
        {
            if view.projection() == crate::json::ArrayProjection::Thinking {
                seq.serialize_element(&item)?;
                continue;
            }
            let detail: DetailInput<'_> =
                serde_json::from_str(item.as_str()).map_err(S::Error::custom)?;
            if !Self::valid_reasoning_metadata(detail.format, detail.id.is_some(), detail.index) {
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
}

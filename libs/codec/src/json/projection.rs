use super::JsonView;
use serde::ser::{Error, SerializeSeq};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ArrayProjection {
    #[default]
    Raw,
    AnthropicTools,
    ResponsesTools,
    ResponsesReasoning,
    ToolUse,
    Thinking,
    Text,
}

impl ArrayProjection {
    pub(super) fn includes(self, value: JsonView<&str>) -> bool {
        match self {
            Self::Raw | Self::AnthropicTools | Self::ResponsesTools => true,
            projection => value
                .member("type")
                .and_then(|kind| {
                    kind.decode_string(&mut [0; 24])
                        .ok()
                        .map(|kind| match projection {
                            Self::ToolUse => kind == "tool_use",
                            Self::Thinking => matches!(kind, "thinking" | "redacted_thinking"),
                            Self::Text => kind == "text",
                            _ => false,
                        })
                })
                .unwrap_or(false),
        }
    }

    pub(super) fn serialize_collection_view<S: serde::Serializer>(
        view: JsonView<&str>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if view.projection() == ArrayProjection::ResponsesReasoning {
            return Self::serialize_responses_reasoning(view, serializer);
        }
        let mut seq = serializer.serialize_seq(None)?;
        for item in view
            .items()
            .ok_or_else(|| S::Error::custom("expected projected array"))?
        {
            seq.serialize_element(&ProjectedItem(view.projection(), item))?;
        }
        seq.end()
    }
}

struct ProjectedItem<'a>(crate::json::ArrayProjection, JsonView<&'a str>);

impl serde::Serialize for ProjectedItem<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use crate::json::ArrayProjection as P;
        use serde::ser::SerializeMap;
        let member = |name| {
            self.1
                .member(name)
                .ok_or_else(|| S::Error::custom("missing projected field"))
        };
        match self.0 {
            P::AnthropicTools | P::ResponsesTools | P::ToolUse => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry("type", "function")?;
                if self.0 == P::ToolUse {
                    map.serialize_entry("id", &member("id")?)?;
                }
                map.serialize_entry("function", &ProjectedFunction(self.0, self.1))?;
                map.end()
            }
            P::Thinking => {
                let mut map = serializer.serialize_map(None)?;
                if let Some(text) = self.1.member("thinking") {
                    map.serialize_entry("type", "reasoning.text")?;
                    map.serialize_entry("text", &text)?;
                    map.serialize_entry("signature", &member("signature")?)?;
                } else {
                    map.serialize_entry("type", "reasoning.encrypted")?;
                    map.serialize_entry("data", &member("data")?)?;
                }
                map.serialize_entry("format", "anthropic-claude-v1")?;
                map.end()
            }
            P::Raw | P::Text | P::ResponsesReasoning => self.1.serialize(serializer),
        }
    }
}

struct ProjectedFunction<'a>(crate::json::ArrayProjection, JsonView<&'a str>);

impl serde::Serialize for ProjectedFunction<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let member = |name| {
            self.1
                .member(name)
                .ok_or_else(|| S::Error::custom("missing function field"))
        };
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("name", &member("name")?)?;
        if self.0 == crate::json::ArrayProjection::ToolUse {
            map.serialize_entry("arguments", member("input")?.as_str())?;
            return map.end();
        }
        let optional = |name| self.1.member(name).filter(|value| value.as_str() != "null");
        if self.0 == crate::json::ArrayProjection::AnthropicTools {
            map.serialize_entry("parameters", &member("input_schema")?)?;
        } else if let Some(parameters) = optional("parameters") {
            map.serialize_entry("parameters", &parameters)?;
        }
        for key in ["description", "strict"] {
            if let Some(value) = optional(key) {
                map.serialize_entry(key, &value)?;
            }
        }
        map.end()
    }
}

impl ArrayProjection {
    fn serialize_responses_reasoning<S: serde::Serializer>(
        view: JsonView<&str>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        struct Detail<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            format: &'static str,
            #[serde(skip_serializing_if = "Option::is_none")]
            id: Option<JsonView<&'a str>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            summary: Option<JsonView<&'a str>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            data: Option<JsonView<&'a str>>,
        }

        let id = view
            .member("id")
            .ok_or_else(|| S::Error::custom("missing reasoning item ID"))?;
        let summary = view
            .member("summary")
            .and_then(JsonView::items)
            .ok_or_else(|| S::Error::custom("missing reasoning summary array"))?;
        let encrypted = view.member("encrypted_content");
        let mut seq = serializer.serialize_seq(None)?;
        for (index, entry) in summary.enumerate() {
            let text = entry
                .member("text")
                .ok_or_else(|| S::Error::custom("missing reasoning summary text"))?;
            seq.serialize_element(&Detail {
                kind: "reasoning.summary",
                format: "openai-responses-v1",
                id: (index == 0 && encrypted.is_none()).then_some(id),
                summary: Some(text),
                data: None,
            })?;
        }
        if let Some(data) = encrypted {
            seq.serialize_element(&Detail {
                kind: "reasoning.encrypted",
                format: "openai-responses-v1",
                id: Some(id),
                summary: None,
                data: Some(data),
            })?;
        }
        seq.end()
    }
}

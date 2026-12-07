use crate::json::JsonView;
use crate::llm::text::component::{JsonSchema, Reasoning, ReasoningEffort, ResponseFormat};
use crate::llm::text::request::encoder::RequestEncodeError;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::ollama::request) struct Options<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_predict: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(
        borrow,
        default,
        deserialize_with = "Options::read_stop",
        skip_serializing_if = "Option::is_none"
    )]
    pub stop: Option<JsonView<&'a str>>,
}

impl Options<'_> {
    pub fn is_empty(&self) -> bool {
        self.num_predict.is_none()
            && self.top_p.is_none()
            && self.top_k.is_none()
            && self.stop.is_none()
    }

    fn read_stop<'de, D: Deserializer<'de>>(de: D) -> Result<Option<JsonView<&'de str>>, D::Error> {
        crate::llm::text::component::Stop::read_stops(de, usize::MAX)
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(untagged)]
pub(in crate::llm::text::protocol::ollama::request) enum Thinking {
    Enabled(bool),
    Level(&'static str),
}

impl TryFrom<&Reasoning> for Thinking {
    type Error = RequestEncodeError;
    fn try_from(value: &Reasoning) -> Result<Self, Self::Error> {
        if value.enabled == Some(false) || value.effort == Some(ReasoningEffort::None) {
            return Ok(Self::Enabled(false));
        }
        Ok(match value.effort {
            Some(ReasoningEffort::Low) => Self::Level("low"),
            Some(ReasoningEffort::Medium) => Self::Level("medium"),
            Some(ReasoningEffort::High) => Self::Level("high"),
            _ => Self::Enabled(true),
        })
    }
}

impl Options<'_> {
    pub(in crate::llm::text::protocol::ollama::request) fn schema_format(
        view: JsonView<&str>,
    ) -> ResponseFormat<&str> {
        ResponseFormat::JsonSchema(JsonSchema {
            name: "response",
            description: None,
            strict: None,
            schema: view,
        })
    }
}

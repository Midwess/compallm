use crate::json::JsonView;
use crate::llm::text::component::{JsonSchema, Reasoning, ReasoningEffort, ResponseFormat, Stop};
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
        deserialize_with = "read_stop",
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
}

fn read_stop<'de, D: Deserializer<'de>>(de: D) -> Result<Option<JsonView<&'de str>>, D::Error> {
    let view = JsonView::deserialize_array(de)?;
    let mut scratch = [0; 4096];
    for item in view.items().into_iter().flatten() {
        if item
            .decode_string(&mut scratch)
            .map_err(serde::de::Error::custom)?
            .is_empty()
        {
            return Err(serde::de::Error::custom("empty Ollama stop sequence"));
        }
    }
    Ok(Some(view))
}

pub(in crate::llm::text::protocol::ollama::request) fn retain_stop<S: AsRef<str>>(
    value: &Stop<S>,
    buffer: &mut Vec<u8>,
) -> Result<(), RequestEncodeError> {
    buffer.clear();
    match value {
        Stop::Null => return Ok(()),
        Stop::Text(value) if !value.as_ref().is_empty() => {
            serde_json::to_writer(buffer, &[value.as_ref()])
        }
        Stop::Array(values) if values.iter().all(|value| !value.as_ref().is_empty()) => {
            buffer.push(b'[');
            for (i, value) in values.iter().enumerate() {
                if i != 0 {
                    buffer.push(b',');
                }
                serde_json::to_writer(&mut *buffer, value.as_ref())
                    .map_err(|_| RequestEncodeError::InvalidState)?;
            }
            buffer.push(b']');
            Ok(())
        }
        Stop::ArrayView(view) => {
            let mut scratch = [0; 4096];
            for item in view
                .borrowed()
                .items()
                .ok_or(RequestEncodeError::InvalidState)?
            {
                if item
                    .decode_string(&mut scratch)
                    .map_err(|_| RequestEncodeError::InvalidState)?
                    .is_empty()
                {
                    return Err(RequestEncodeError::InvalidState);
                }
            }
            buffer.extend_from_slice(view.as_ref().as_bytes());
            Ok(())
        }
        _ => return Err(RequestEncodeError::InvalidState),
    }
    .map_err(|_| RequestEncodeError::InvalidState)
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

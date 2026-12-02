use super::reasoning::{ThinkingConfig, ThinkingSettings};
use crate::json::JsonView;
use crate::llm::text::component::{JsonSchema, Reasoning, ResponseFormat, Stop};
use crate::llm::text::request::encoder::RequestEncodeError;
use serde::{Deserialize, Serialize};

#[derive(Default, Debug)]
pub(in crate::llm::text::protocol::gemini::request) struct Scalars {
    pub reasoning: Option<Reasoning>,
    pub max_output_tokens: Option<u32>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::llm::text::protocol::gemini::request) struct GenerationConfig<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_config: Option<ThinkingConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_k: Option<u32>,
    #[serde(
        borrow,
        default,
        deserialize_with = "compallm_serde_rules::borrowed::optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    response_mime_type: Option<&'a str>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    response_json_schema: Option<JsonView<&'a str>>,
    #[serde(
        borrow,
        default,
        deserialize_with = "read_stops",
        skip_serializing_if = "Option::is_none"
    )]
    pub stop_sequences: Option<JsonView<&'a str>>,
}

fn read_stops<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<JsonView<&'de str>>, D::Error> {
    let view = JsonView::deserialize_array(de)?;
    let mut count = 0;
    let mut scratch = [0; 4096];
    for item in view.items().into_iter().flatten() {
        count += 1;
        if count > 5
            || item
                .decode_string(&mut scratch)
                .map_err(serde::de::Error::custom)?
                .is_empty()
        {
            return Err(serde::de::Error::custom("invalid Gemini stop sequences"));
        }
    }
    Ok(Some(view))
}

pub(in crate::llm::text::protocol::gemini::request) fn retain_stops<S: AsRef<str>>(
    stop: &Stop<S>,
    scratch: &mut Vec<u8>,
) -> Result<(), RequestEncodeError> {
    scratch.clear();
    match stop {
        Stop::Null => return Ok(()),
        Stop::Text(text) if !text.as_ref().is_empty() => {
            serde_json::to_writer(&mut *scratch, &[text.as_ref()])
        }
        Stop::Array(values)
            if values.len() <= 5 && values.iter().all(|v| !v.as_ref().is_empty()) =>
        {
            scratch.push(b'[');
            for (i, value) in values.iter().enumerate() {
                if i != 0 {
                    scratch.push(b',');
                }
                serde_json::to_writer(&mut *scratch, value.as_ref())
                    .map_err(|_| RequestEncodeError::InvalidState)?;
            }
            scratch.push(b']');
            Ok(())
        }
        Stop::ArrayView(view) => {
            let mut decoded = [0; 4096];
            for (index, item) in view
                .borrowed()
                .items()
                .ok_or(RequestEncodeError::InvalidState)?
                .enumerate()
            {
                if index >= 5
                    || item
                        .decode_string(&mut decoded)
                        .map_err(|_| RequestEncodeError::InvalidState)?
                        .is_empty()
                {
                    return Err(RequestEncodeError::InvalidState);
                }
            }
            scratch.extend_from_slice(view.as_ref().as_bytes());
            Ok(())
        }
        _ => return Err(RequestEncodeError::InvalidState),
    }
    .map_err(|_| RequestEncodeError::InvalidState)
}

impl<'a> GenerationConfig<'a> {
    pub(in crate::llm::text::protocol::gemini::request) fn empty(&self) -> bool {
        self.thinking_config.is_none()
            && self.max_output_tokens.is_none()
            && self.top_p.is_none()
            && self.top_k.is_none()
            && self.response_mime_type.is_none()
            && self.stop_sequences.is_none()
    }
}

impl<'a> TryFrom<GenerationConfig<'a>> for (Scalars, Option<ResponseFormat<&'a str>>) {
    type Error = &'static str;

    fn try_from(config: GenerationConfig<'a>) -> Result<Self, Self::Error> {
        let format = match (config.response_mime_type, config.response_json_schema) {
            (None, None) => None,
            (Some("text/plain"), None) => Some(ResponseFormat::Text),
            (Some("application/json"), None) => Some(ResponseFormat::JsonObject),
            (Some("application/json"), Some(schema)) => {
                Some(ResponseFormat::JsonSchema(JsonSchema {
                    name: "response",
                    description: None,
                    strict: None,
                    schema,
                }))
            }
            _ => return Err("unsupported Gemini response format"),
        };
        if config.max_output_tokens == Some(0)
            || config.top_p.is_some_and(|v| !(0.0..=1.0).contains(&v))
        {
            return Err("invalid Gemini generation settings");
        }
        Ok((
            Scalars {
                reasoning: config
                    .thinking_config
                    .map(|thinking_config| {
                        Reasoning::try_from(ThinkingSettings { thinking_config })
                    })
                    .transpose()?,
                max_output_tokens: config.max_output_tokens,
                top_p: config.top_p,
                top_k: config.top_k,
            },
            format,
        ))
    }
}

impl<'a, S: AsRef<str>> TryFrom<(&Scalars, Option<&'a ResponseFormat<S>>)>
    for GenerationConfig<'a>
{
    type Error = RequestEncodeError;

    fn try_from(
        (scalars, format): (&Scalars, Option<&'a ResponseFormat<S>>),
    ) -> Result<Self, Self::Error> {
        let (response_mime_type, response_json_schema) = match format {
            None => (None, None),
            Some(ResponseFormat::Text) => (Some("text/plain"), None),
            Some(ResponseFormat::JsonObject) => (Some("application/json"), None),
            Some(ResponseFormat::JsonSchema(schema))
                if schema.strict != Some(false) && schema.schema.borrowed().members().is_some() =>
            {
                (Some("application/json"), Some(schema.schema.borrowed()))
            }
            _ => return Err(Self::Error::InvalidState),
        };
        Ok(Self {
            thinking_config: scalars
                .reasoning
                .filter(|value| *value != Reasoning::default())
                .map(ThinkingSettings::try_from)
                .transpose()?
                .map(|value| value.thinking_config),
            max_output_tokens: scalars.max_output_tokens,
            top_p: scalars.top_p,
            top_k: scalars.top_k,
            response_mime_type,
            response_json_schema,
            stop_sequences: None,
        })
    }
}

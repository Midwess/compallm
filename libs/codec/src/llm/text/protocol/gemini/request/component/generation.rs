use super::reasoning::{ThinkingConfig, ThinkingSettings};
use crate::json::JsonView;
use crate::llm::text::component::{JsonSchema, Reasoning, ResponseFormat};
use crate::llm::text::request::encoder::RequestEncodeError;
use serde::{Deserialize, Serialize};

#[derive(Default, Debug)]
pub(in crate::llm::text::protocol::gemini::request) struct Scalars {
    pub reasoning: Option<Reasoning>,
    pub max_output_tokens: Option<u32>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    pub extra: ExtraSettings,
}

/// Settings that only the fallback decoder reads.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(in crate::llm::text::protocol::gemini::request) struct ExtraSettings {
    pub temperature: Option<f64>,
    pub seed: Option<i64>,
    pub presence_penalty: Option<f64>,
    pub frequency_penalty: Option<f64>,
    pub response_logprobs: Option<bool>,
    pub logprobs: Option<u32>,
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
        deserialize_with = "GenerationConfig::read_stops",
        skip_serializing_if = "Option::is_none"
    )]
    pub stop_sequences: Option<JsonView<&'a str>>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    seed: Option<i64>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    presence_penalty: Option<f64>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    frequency_penalty: Option<f64>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    response_logprobs: Option<bool>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    logprobs: Option<u32>,
}

impl GenerationConfig<'_> {
    fn read_stops<'de, D: serde::Deserializer<'de>>(
        de: D,
    ) -> Result<Option<JsonView<&'de str>>, D::Error> {
        crate::llm::text::component::Stop::read_stops(de, 5)
    }
}

impl<'a> GenerationConfig<'a> {
    pub(in crate::llm::text::protocol::gemini::request) fn empty(&self) -> bool {
        self.thinking_config.is_none()
            && self.max_output_tokens.is_none()
            && self.top_p.is_none()
            && self.top_k.is_none()
            && self.response_mime_type.is_none()
            && self.stop_sequences.is_none()
            && self.temperature.is_none()
            && self.seed.is_none()
            && self.presence_penalty.is_none()
            && self.frequency_penalty.is_none()
            && self.response_logprobs.is_none()
            && self.logprobs.is_none()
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
                extra: ExtraSettings::default(),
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
            temperature: scalars.extra.temperature,
            seed: scalars.extra.seed,
            presence_penalty: scalars.extra.presence_penalty,
            frequency_penalty: scalars.extra.frequency_penalty,
            response_logprobs: scalars.extra.response_logprobs,
            logprobs: scalars.extra.logprobs,
        })
    }
}

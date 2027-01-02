use super::component::{ConfiguredReasoning, ReasoningWire, Request};
use crate::encoder::{Encoder, EncoderStatus};
use crate::json::JsonView;
use crate::json::{JsonEncoder, JsonToken};
use crate::llm::text::component::{Setting, TextRequestComponent, WebSearch};
pub use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::encoder::TextRequestEncoder;
use crate::llm::text::request::fallback::{SettingValue, openai_setting};
use crate::llm::text::request::image::PendingToolImages;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompatibleOpenAIRequestEncoderConfiguration<'model> {
    pub model: Option<&'model str>,
    pub reasoning_effort: Option<crate::llm::text::component::ReasoningEffort>,
}

#[derive(Debug)]
pub struct CompatibleOpenAIRequestEncoder<'model> {
    model: Option<&'model str>,
    request: TextRequestEncoder<Field>,
    has_model: bool,
    has_messages: bool,
    pending_tool_images: PendingToolImages,
    reasoning: Option<crate::llm::text::component::Reasoning>,
    reasoning_effort: Option<crate::llm::text::component::ReasoningEffort>,
    reasoning_written: bool,
}

impl<'model> CompatibleOpenAIRequestEncoder<'model> {
    pub fn new(
        json: JsonEncoder,
        configuration: CompatibleOpenAIRequestEncoderConfiguration<'model>,
    ) -> Self {
        Self {
            request: TextRequestEncoder::new(json, Field::Messages, "messages"),
            model: configuration.model,
            has_model: false,
            has_messages: false,
            pending_tool_images: PendingToolImages::default(),
            reasoning: None,
            reasoning_effort: configuration.reasoning_effort,
            reasoning_written: false,
        }
    }

    fn encode_message<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: &TextRequestComponent<S>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        let status = self
            .request
            .encode_message_item(&Request(component), output)?;
        if matches!(status, EncoderStatus::ComponentFinished { .. }) {
            self.has_messages = true;
            if let Some(parts) = PendingToolImages::tool_images(component) {
                self.pending_tool_images.retain(parts);
            }
        }
        Ok(status)
    }

    fn configured_reasoning(&self) -> ConfiguredReasoning {
        let reasoning = self.reasoning.unwrap_or_default();
        let effort = self.reasoning_effort.or(reasoning.effort);
        ConfiguredReasoning {
            enabled: reasoning.enabled,
            effort,
            max_tokens: effort.is_none().then_some(reasoning.max_tokens).flatten(),
            exclude: reasoning.exclude,
        }
    }

    fn complete_component(
        &mut self,
        result: Result<EncoderStatus, RequestEncodeError>,
    ) -> Result<EncoderStatus, RequestEncodeError> {
        if matches!(&result, Ok(EncoderStatus::ComponentFinished { .. })) {
            self.has_model |= self.request.field() == Some(Field::Model);
            self.reasoning_written |= self.request.field() == Some(Field::Reasoning);
        }
        self.request.complete_component(&result);
        result
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        if self.request.field().is_some() || !self.has_model || !self.has_messages {
            return Err(RequestEncodeError::Incomplete);
        }
        self.request.start_finalizing();
        let mut written = match self.request.prepare_output(output)? {
            EncoderStatus::ComponentFinished { written } => written,
            status => return Ok(status),
        };
        if !self.reasoning_written && self.reasoning_effort.is_some() {
            let value = self.configured_reasoning();
            match self
                .request
                .encode_value(Some("reasoning"), &value, &mut output[written..])?
            {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.reasoning_written = true;
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        }
        match self.request.close(&mut output[written..])? {
            EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                written: written + count,
            }),
            EncoderStatus::Finished { written: count } => Ok(EncoderStatus::Finished {
                written: written + count,
            }),
            _ => Err(RequestEncodeError::InvalidState),
        }
    }

    pub fn finish(self) -> Result<(), RequestEncodeError> {
        <Self as Encoder<TextRequestComponent>>::finish(self)
    }
}

impl<S: serde::Serialize + AsRef<str>> Encoder<TextRequestComponent<S>>
    for CompatibleOpenAIRequestEncoder<'_>
{
    type Error = RequestEncodeError;

    fn next(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        if self.request.check(component.is_some())? {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        let prefix = match self
            .pending_tool_images
            .flush(&mut self.request, component.as_deref(), output)
            .inspect_err(|_| self.request.poison())?
        {
            EncoderStatus::ComponentFinished { written } => written,
            status => return Ok(status),
        };
        self.encode(component, &mut output[prefix..])
            .map(|status| match status {
                EncoderStatus::NeedOutput { written } => EncoderStatus::NeedOutput {
                    written: prefix + written,
                },
                EncoderStatus::ComponentFinished { written } => EncoderStatus::ComponentFinished {
                    written: prefix + written,
                },
                EncoderStatus::Finished { written } => EncoderStatus::Finished {
                    written: prefix + written,
                },
            })
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.request.finish()
    }
}

impl CompatibleOpenAIRequestEncoder<'_> {
    fn encode<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use crate::llm::text::component::{Stop, ToolChoice};
        use TextRequestComponent as C;

        if self.request.check(component.is_some())? {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        if let Some(component) = component.as_deref() {
            let field = Field::for_component(component);
            let Some(field) = field else {
                if self.request.field().is_some() {
                    self.request.poison();
                    return Err(RequestEncodeError::InvalidState);
                }
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            };
            if self.request.field().is_none() {
                match component {
                    C::Model(value)
                        if self.has_model
                            || value.as_ref().is_empty()
                            || self.model == Some("") =>
                    {
                        self.request.poison();
                        return Err(RequestEncodeError::InvalidState);
                    }
                    C::MaxTokens(0) => {
                        self.request.poison();
                        return Err(RequestEncodeError::InvalidState);
                    }
                    C::TopP(value) if !value.is_finite() || !(0.0..=1.0).contains(value) => {
                        self.request.poison();
                        return Err(RequestEncodeError::InvalidState);
                    }
                    _ => {}
                }
            }
            self.request.set_field(field)?;
        }

        let mut token = match component.as_deref() {
            Some(C::Model(value)) => {
                JsonToken::ValueString(Some("model"), self.model.unwrap_or_else(|| value.as_ref()))
            }
            Some(component @ C::Message(_)) => {
                let result = self.encode_message(component, output);
                return self.complete_component(result);
            }
            Some(component @ C::Tools(_)) => {
                let result = self
                    .request
                    .encode_value(Some("tools"), &Request(component), output);
                return self.complete_component(result);
            }
            Some(component @ C::ToolChoice(choice)) => JsonToken::ValueString(
                Some("tool_choice"),
                match choice {
                    ToolChoice::Auto => "auto",
                    ToolChoice::None => "none",
                    ToolChoice::Required => "required",
                    ToolChoice::Function(_) => {
                        let result = self.request.encode_value(
                            Some("tool_choice"),
                            &Request(component),
                            output,
                        );
                        return self.complete_component(result);
                    }
                },
            ),
            Some(C::ParallelToolCalls(value)) => {
                JsonToken::ValueBoolean(Some("parallel_tool_calls"), *value)
            }
            Some(C::MaxTokens(value)) => {
                JsonToken::ValueNumber(Some("max_tokens"), (*value).into())
            }
            Some(C::Reasoning(value)) if value.between_tools => {
                self.request.clear_field();
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            }
            Some(C::Reasoning(value)) => {
                if ReasoningWire::validate(value).is_err() {
                    self.request.poison();
                    return Err(RequestEncodeError::InvalidState);
                }
                self.reasoning = Some(*value);
                let value = self.configured_reasoning();
                let result = self.request.encode_value(Some("reasoning"), &value, output);
                return self.complete_component(result);
            }
            Some(C::TopP(value)) => JsonToken::ValueNumber(
                Some("top_p"),
                serde_json::Number::from_f64(*value).ok_or(RequestEncodeError::InvalidState)?,
            ),
            Some(C::TopK(value)) => JsonToken::ValueNumber(Some("top_k"), (*value).into()),
            Some(C::Stop(Stop::Text(value))) => {
                JsonToken::ValueString(Some("stop"), value.as_ref())
            }
            Some(C::Stop(Stop::Null)) => JsonToken::ValueNull(Some("stop")),
            Some(
                component @ (C::Stop(Stop::Array(_) | Stop::ArrayView(_))
                | C::ResponseFormat(_)
                | C::Provider(_)
                | C::StreamOptions(Some(_))),
            ) => {
                let key = self
                    .request
                    .field()
                    .ok_or(RequestEncodeError::InvalidState)?
                    .key();
                let result = self.request.encode_value(key, &Request(component), output);
                return self.complete_component(result);
            }
            Some(C::Stream(value)) => JsonToken::ValueBoolean(Some("stream"), *value),
            Some(C::StreamOptions(None)) => JsonToken::ValueNull(Some("stream_options")),
            Some(C::Setting(setting)) => {
                let result = match setting {
                    Setting::WebSearch(search) => self.request.encode_value(
                        Some("web_search_options"),
                        &SearchOptions::from(search),
                        output,
                    ),
                    setting => match chat_setting(setting) {
                        Some((key, value)) => self.request.encode_value(Some(key), &value, output),
                        None => Ok(EncoderStatus::ComponentFinished { written: 0 }),
                    },
                };
                return self.complete_component(result);
            }
            Some(_) => {
                self.request.poison();
                return Err(RequestEncodeError::InvalidState);
            }
            None => {
                let result = self.finalize(output);
                if result.is_err() {
                    self.request.poison();
                }
                return result;
            }
        };
        let result = self.request.encode_token(&mut token, output);
        self.complete_component(result)
    }
}

fn chat_setting<S: AsRef<str>>(setting: &Setting<S>) -> Option<(&'static str, SettingValue<'_>)> {
    use SettingValue as V;
    Some(match setting {
        Setting::Seed(value) => ("seed", V::Integer(*value)),
        Setting::PresencePenalty(value) => ("presence_penalty", V::Decimal(*value)),
        Setting::FrequencyPenalty(value) => ("frequency_penalty", V::Decimal(*value)),
        Setting::LogProbs { top: None } => ("logprobs", V::Flag(true)),
        Setting::Verbosity(value) => ("verbosity", V::Text(value.as_ref())),
        setting => return openai_setting(setting),
    })
}

#[derive(serde::Serialize)]
struct SearchOptions<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    search_context_size: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_location: Option<SearchLocation<'a>>,
}

#[derive(serde::Serialize)]
struct SearchLocation<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    approximate: JsonView<&'a str>,
}

impl<'a, S: AsRef<str>> From<&'a WebSearch<S>> for SearchOptions<'a> {
    fn from(search: &'a WebSearch<S>) -> Self {
        Self {
            search_context_size: search.context_size.as_ref().map(AsRef::as_ref),
            user_location: search.location.as_ref().map(|location| SearchLocation {
                kind: "approximate",
                approximate: location.borrowed(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Model,
    Messages,
    Tools,
    ToolChoice,
    ParallelToolCalls,
    MaxTokens,
    Reasoning,
    TopP,
    TopK,
    Stop,
    ResponseFormat,
    Provider,
    Stream,
    StreamOptions,
    Setting,
}

impl Field {
    fn for_component<S>(component: &TextRequestComponent<S>) -> Option<Self> {
        use TextRequestComponent as C;
        Some(match component {
            C::Model(_) => Self::Model,
            C::Message(_) => Self::Messages,
            C::Tools(_) => Self::Tools,
            C::ToolChoice(_) => Self::ToolChoice,
            C::ParallelToolCalls(_) => Self::ParallelToolCalls,
            C::MaxTokens(_) => Self::MaxTokens,
            C::Reasoning(_) => Self::Reasoning,
            C::TopP(_) => Self::TopP,
            C::TopK(_) => Self::TopK,
            C::Stop(_) => Self::Stop,
            C::ResponseFormat(_) => Self::ResponseFormat,
            C::Provider(_) => Self::Provider,
            C::Stream(_) => Self::Stream,
            C::StreamOptions(_) => Self::StreamOptions,
            C::Setting(_) => Self::Setting,
            _ => return None,
        })
    }

    fn key(self) -> Option<&'static str> {
        Some(match self {
            Self::Messages | Self::Setting => return None,
            Self::Model => "model",
            Self::Tools => "tools",
            Self::ToolChoice => "tool_choice",
            Self::ParallelToolCalls => "parallel_tool_calls",
            Self::MaxTokens => "max_tokens",
            Self::Reasoning => "reasoning",
            Self::TopP => "top_p",
            Self::TopK => "top_k",
            Self::Stop => "stop",
            Self::ResponseFormat => "response_format",
            Self::Provider => "provider",
            Self::Stream => "stream",
            Self::StreamOptions => "stream_options",
        })
    }
}

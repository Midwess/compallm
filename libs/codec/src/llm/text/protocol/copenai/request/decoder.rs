use super::component::{
    ChatTools, FormatInput, FunctionChoice, MessageInput, ProviderWire, ReasoningWire, Stops,
    StreamOptionsWire,
};
use super::fallback;
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::{JsonDecoder, JsonToken};
use crate::llm::text::component::{
    Provider, Reasoning, Stop, StreamOptions, TextRequestComponent, ToolChoice,
};
use crate::llm::text::request::decoder::{CaptureMode, Ready, RequestStep, TextRequestDecoder};
use crate::llm::text::request::fallback::{Replay, scalar};
use serde_with::de::DeserializeAsWrap as Input;

#[derive(Clone, Copy, Debug)]
enum Field {
    Messages,
    Tools,
    Stop,
    ResponseFormat,
    ToolChoice,
    Provider,
    Reasoning,
    StreamOptions,
    Extra,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompatibleOpenAIRequestDecoderConfiguration {
    pub allow_matching_token_limit_aliases: bool,
}

#[derive(Debug)]
enum TokenLimit {
    Legacy(u32),
    Completion(u32),
    Both,
}

#[derive(Debug)]
pub struct CompatibleOpenAIRequestDecoder {
    request: TextRequestDecoder<Field>,
    configuration: CompatibleOpenAIRequestDecoderConfiguration,
    token_limit: Option<TokenLimit>,
    have_reasoning: bool,
    have_model: bool,
    have_messages: bool,
    replay: Replay,
    extra: String,
}

impl CompatibleOpenAIRequestDecoder {
    pub fn new(json: JsonDecoder) -> Self {
        Self::with_configuration(json, Default::default())
    }

    pub fn with_configuration(
        json: JsonDecoder,
        configuration: CompatibleOpenAIRequestDecoderConfiguration,
    ) -> Self {
        Self {
            request: TextRequestDecoder::new(json),
            configuration,
            token_limit: None,
            have_reasoning: false,
            have_model: false,
            have_messages: false,
            replay: Replay::default(),
            extra: String::new(),
        }
    }
}

impl Decoder for CompatibleOpenAIRequestDecoder {
    type Component<'a> = TextRequestComponent<&'a str>;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use TextRequestComponent as C;

        self.request.begin()?;
        if !self.replay.is_empty() {
            self.request.complete();
            return Ok(DecoderStatus::Component(self.replay.advance()));
        }
        let (ready, source) = loop {
            let (step, source) = self.request.advance(input, eof)?;
            match step {
                RequestStep::NeedInput => {
                    self.request.complete();
                    return Ok(DecoderStatus::NeedInput);
                }
                RequestStep::Finished => {
                    self.request.complete();
                    return Ok(DecoderStatus::Finished);
                }
                RequestStep::Closed => {
                    if !self.have_model || !self.have_messages {
                        return Err(DecoderError::InvalidInput(
                            "model and messages are required",
                        ));
                    }
                }
                RequestStep::Value(field) => break (Ready::Value(field), source),
                RequestStep::Token => {
                    let field = match self.request.current(source)? {
                        JsonToken::ArrayStart(Some(key)) => match key {
                            "messages" => Field::Messages,
                            "tools" => Field::Tools,
                            "stop" => Field::Stop,
                            key => {
                                key.clone_into(&mut self.extra);
                                Field::Extra
                            }
                        },
                        JsonToken::ObjectStart(Some(key)) => match key {
                            "provider" => Field::Provider,
                            "reasoning" => Field::Reasoning,
                            "response_format" => Field::ResponseFormat,
                            "stream_options" => Field::StreamOptions,
                            "tool_choice" => Field::ToolChoice,
                            key => {
                                key.clone_into(&mut self.extra);
                                Field::Extra
                            }
                        },
                        JsonToken::ValueNumber(
                            Some(key @ ("max_tokens" | "max_completion_tokens")),
                            value,
                        ) => {
                            let value = value
                                .as_u64()
                                .and_then(|value| u32::try_from(value).ok())
                                .filter(|value| *value > 0)
                                .ok_or(DecoderError::InvalidInput("invalid token limit"))?;
                            let limit = if key == "max_tokens" {
                                TokenLimit::Legacy(value)
                            } else {
                                TokenLimit::Completion(value)
                            };
                            match (&self.token_limit, limit) {
                                (None, limit) => {
                                    self.token_limit = Some(limit);
                                    self.request.complete();
                                    return Ok(DecoderStatus::Component(C::MaxTokens(value)));
                                }
                                (
                                    Some(TokenLimit::Legacy(first)),
                                    TokenLimit::Completion(second),
                                )
                                | (
                                    Some(TokenLimit::Completion(first)),
                                    TokenLimit::Legacy(second),
                                ) if self.configuration.allow_matching_token_limit_aliases
                                    && *first == second =>
                                {
                                    self.token_limit = Some(TokenLimit::Both);
                                    continue;
                                }
                                _ => {
                                    return Err(DecoderError::InvalidInput(
                                        "conflicting token limits",
                                    ));
                                }
                            }
                        }
                        _ => {
                            if matches!(
                                self.request.current(source)?,
                                JsonToken::ValueNull(Some(key))
                                    if !matches!(key, "model" | "stop" | "stream_options")
                            ) {
                                continue;
                            }
                            break (Ready::Scalar, source);
                        }
                    };
                    let mode = if matches!(field, Field::Messages) {
                        CaptureMode::Items
                    } else {
                        CaptureMode::Value
                    };
                    self.request
                        .enter(field, mode, matches!(field, Field::Messages))?;
                    if matches!(mode, CaptureMode::Value) {
                        if let Some(source) =
                            self.request.advance_opened_value(input, source, eof)?
                        {
                            break (Ready::Value(field), source);
                        }
                        self.request.complete();
                        return Ok(DecoderStatus::NeedInput);
                    }
                }
            }
        };
        let json = &self.request;
        let component = match ready {
            Ready::Scalar => {
                let component = match json.current(source)? {
                    JsonToken::ValueString(Some("model"), value) if !value.is_empty() => {
                        C::Model(value)
                    }
                    JsonToken::ValueString(Some("stop"), value)
                        if !value.is_empty() && value.len() <= 4096 =>
                    {
                        C::Stop(Stop::Text(value))
                    }
                    JsonToken::ValueString(Some("tool_choice" | "function_call"), value) => {
                        C::ToolChoice(match value {
                            "auto" => ToolChoice::Auto,
                            "none" => ToolChoice::None,
                            "required" => ToolChoice::Required,
                            _ => return Err(DecoderError::InvalidInput("invalid tool choice")),
                        })
                    }
                    JsonToken::ValueBoolean(Some("stream"), value) => C::Stream(value),
                    JsonToken::ValueBoolean(Some("parallel_tool_calls"), value) => {
                        C::ParallelToolCalls(value)
                    }
                    JsonToken::ValueNull(Some("stop")) => C::Stop(Stop::Null),
                    JsonToken::ValueNull(Some("stream_options")) => C::StreamOptions(None),
                    JsonToken::ValueNumber(Some("top_p"), value) => {
                        let value = value
                            .as_f64()
                            .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
                            .ok_or(DecoderError::InvalidInput("invalid top_p"))?;
                        C::TopP(value)
                    }
                    JsonToken::ValueNumber(Some("top_k"), value) => C::TopK(
                        value
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok())
                            .ok_or(DecoderError::InvalidInput("invalid top_k"))?,
                    ),
                    JsonToken::ValueString(Some("model" | "stop"), _) => {
                        return Err(DecoderError::InvalidInput("invalid request text"));
                    }
                    JsonToken::ValueString(Some("reasoning_effort"), value) => {
                        C::Reasoning(Reasoning {
                            effort: Some(
                                ReasoningWire::parse_effort(value)
                                    .map_err(DecoderError::InvalidInput)?,
                            ),
                            ..Reasoning::default()
                        })
                    }
                    token => {
                        let (key, value) =
                            scalar(&token).ok_or(DecoderError::Unsupported("request scalar"))?;
                        self.replay.start(fallback::field(
                            key,
                            crate::json::JsonView::from_validated(&value),
                        )?)
                    }
                };
                if matches!(component, TextRequestComponent::Model(_)) {
                    self.have_model = true;
                }
                component
            }
            Ready::Value(field) => match field {
                Field::Messages => {
                    self.have_messages = true;
                    match json
                        .deserialize_current::<MessageInput<'_>>(source)
                        .and_then(|value| value.try_into().map_err(DecoderError::InvalidInput))
                    {
                        Ok(message) => C::Message(message),
                        Err(_) => self
                            .replay
                            .start(fallback::message(json.captured(source)?)?),
                    }
                }
                Field::Tools => match json.deserialize_current::<ChatTools<'_>>(source) {
                    Ok(tools) => C::Tools(tools.0),
                    Err(_) => self
                        .replay
                        .start(fallback::field("tools", json.captured(source)?)?),
                },
                Field::Stop => C::Stop(json.deserialize_current::<Stops<'_>>(source)?.0),
                Field::ResponseFormat => C::ResponseFormat(
                    json.deserialize_current::<FormatInput<'_>>(source)?
                        .try_into()
                        .map_err(DecoderError::InvalidInput)?,
                ),
                Field::ToolChoice => match json.deserialize_current::<FunctionChoice<'_>>(source) {
                    Ok(choice) => C::ToolChoice(choice.into()),
                    Err(_) => self
                        .replay
                        .start(fallback::field("tool_choice", json.captured(source)?)?),
                },
                Field::Provider => C::Provider(
                    json.deserialize_current::<Input<Provider, ProviderWire>>(source)?
                        .into_inner(),
                ),
                Field::Reasoning => C::Reasoning(
                    json.deserialize_current::<Input<Reasoning, ReasoningWire>>(source)?
                        .into_inner(),
                ),
                Field::StreamOptions => match json
                    .deserialize_current::<Input<StreamOptions, StreamOptionsWire>>(source)
                {
                    Ok(options) => C::StreamOptions(Some(options.into_inner())),
                    Err(_) => self
                        .replay
                        .start(fallback::field("stream_options", json.captured(source)?)?),
                },
                Field::Extra => self
                    .replay
                    .start(fallback::field(&self.extra, json.captured(source)?)?),
            },
        };
        if matches!(component, C::Reasoning(_)) {
            if self.have_reasoning {
                return Err(DecoderError::InvalidInput("conflicting reasoning settings"));
            }
            self.have_reasoning = true;
        }
        self.request.complete();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if !self.replay.is_empty() {
            return Err(DecoderError::IncompleteInput);
        }
        self.request.finish()
    }
}

use super::component::{
    BlockOutput, Choice, Effort, Format, MessageOutput, OutputConfig, ReasoningOutput, StopOutput,
    Thinking, ToolsOutput,
};
use crate::encoder::{Encoder, EncoderStatus};
use crate::json::{JsonEncoder, JsonToken};
use crate::llm::text::component::{Message, ReasoningEffort, Role, TextRequestComponent};
pub use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::encoder::TextRequestEncoder;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnthropicRequestEncoderConfiguration<'model> {
    pub model: Option<&'model str>,
    pub reasoning_effort: Option<ReasoningEffort>,
}

#[derive(Debug)]
pub struct AnthropicRequestEncoder<'model> {
    model: Option<&'model str>,
    request: TextRequestEncoder<Field>,
    has_model: bool,
    has_messages: bool,
    has_token_limit: bool,
    has_system: bool,
    reasoning_effort: Option<ReasoningEffort>,
    output_config_written: bool,
    parallel: Option<bool>,
    tool_choice_written: bool,
    results: ResultGroup,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ResultGroup {
    #[default]
    Idle,
    Messages,
    Object,
    Role,
    Content,
    Result,
    Open,
    CloseArray,
    CloseObject,
}

impl<'model> AnthropicRequestEncoder<'model> {
    pub fn new(
        json: JsonEncoder,
        configuration: AnthropicRequestEncoderConfiguration<'model>,
    ) -> Self {
        Self {
            request: TextRequestEncoder::new(json, Field::Messages, "messages"),
            model: configuration.model,
            has_model: false,
            has_messages: false,
            has_token_limit: false,
            has_system: false,
            reasoning_effort: configuration.reasoning_effort,
            output_config_written: false,
            parallel: None,
            tool_choice_written: false,
            results: ResultGroup::Idle,
        }
    }

    fn encode_result<S: AsRef<str>>(
        &mut self,
        message: &Message<S>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use ResultGroup as G;
        let block =
            BlockOutput::tool_result(message).map_err(|_| RequestEncodeError::InvalidState)?;
        if matches!(self.results, G::CloseArray | G::CloseObject)
            || (self.results == G::Idle && self.request.field().is_some())
        {
            return Err(RequestEncodeError::InvalidState);
        }
        self.request.set_field(Field::Messages)?;
        if self.results == G::Idle {
            self.results = G::Messages;
        } else if self.results == G::Open {
            self.results = G::Result;
        }
        let mut written = 0;
        loop {
            let next = match self.results {
                G::Messages => G::Object,
                G::Object => G::Role,
                G::Role => G::Content,
                G::Content => G::Result,
                G::Result => G::Open,
                _ => return Err(RequestEncodeError::InvalidState),
            };
            let out = &mut output[written..];
            let status = match self.results {
                G::Messages => self.request.prepare_messages(out),
                G::Object => self
                    .request
                    .encode_token(&mut JsonToken::ObjectStart(None), out),
                G::Role => self
                    .request
                    .encode_token(&mut JsonToken::ValueString(Some("role"), "user"), out),
                G::Content => self
                    .request
                    .encode_token(&mut JsonToken::ArrayStart(Some("content")), out),
                G::Result => self.request.encode_value(None, &block, out),
                _ => return Err(RequestEncodeError::InvalidState),
            }?;
            match status {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.results = next;
                    if next == G::Open {
                        self.has_messages = true;
                        return Ok(EncoderStatus::ComponentFinished { written });
                    }
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        }
    }

    fn close_results(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        use ResultGroup as G;
        if self.results == G::Open {
            self.request.set_field(Field::Messages)?;
            self.results = G::CloseArray;
        }
        let mut written = 0;
        while self.results != G::Idle {
            let (mut token, next) = match self.results {
                G::CloseArray => (JsonToken::ArrayEnd, G::CloseObject),
                G::CloseObject => (JsonToken::ObjectEnd, G::Idle),
                _ => return Err(RequestEncodeError::InvalidState),
            };
            match self
                .request
                .encode_token(&mut token, &mut output[written..])?
            {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.results = next;
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
            if self.results == G::Idle {
                self.request.clear_field();
            }
        }
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn encode_message<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: &TextRequestComponent<S>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        let written = match self.request.prepare_messages(output)? {
            EncoderStatus::ComponentFinished { written } => written,
            status => return Ok(status),
        };
        match self.request.encode_value(
            None,
            &MessageOutput::try_from(match component {
                TextRequestComponent::Message(message) => message,
                _ => return Err(RequestEncodeError::InvalidState),
            })
            .map_err(|_| RequestEncodeError::InvalidState)?,
            &mut output[written..],
        )? {
            EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                written: written + count,
            }),
            EncoderStatus::ComponentFinished { written: count } => {
                self.has_messages = true;
                Ok(EncoderStatus::ComponentFinished {
                    written: written + count,
                })
            }
            EncoderStatus::Finished { .. } => Err(RequestEncodeError::InvalidState),
        }
    }

    fn complete_component(
        &mut self,
        result: Result<EncoderStatus, RequestEncodeError>,
    ) -> Result<EncoderStatus, RequestEncodeError> {
        if matches!(&result, Ok(EncoderStatus::ComponentFinished { .. })) {
            self.has_model |= self.request.field() == Some(Field::Model);
            self.has_token_limit |= self.request.field() == Some(Field::MaxTokens);
            self.has_system |= self.request.field() == Some(Field::System);
        }
        self.request.complete_component(&result);
        result
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        if self.request.field().is_some()
            || !self.has_model
            || !self.has_messages
            || !self.has_token_limit
        {
            return Err(RequestEncodeError::Incomplete);
        }
        self.request.start_finalizing();
        let mut written = 0;
        if let Some(effort) = self.reasoning_effort {
            let value =
                ReasoningOutput::try_from(effort).map_err(|_| RequestEncodeError::InvalidState)?;
            match self
                .request
                .encode_value(Some("output_config"), &value, output)?
            {
                EncoderStatus::NeedOutput { written } => {
                    return Ok(EncoderStatus::NeedOutput { written });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written = count;
                    self.reasoning_effort = None;
                }
                _ => return Err(RequestEncodeError::InvalidState),
            }
        }
        if let Some(parallel) = self.parallel {
            let mut choice = Choice::from(&crate::llm::text::component::ToolChoice::<&str>::Auto);
            choice.disable_parallel_tool_use = Some(!parallel);
            match self
                .request
                .encode_value(Some("tool_choice"), &choice, &mut output[written..])?
            {
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.parallel = None;
                }
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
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
    for AnthropicRequestEncoder<'_>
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
        if let Some(TextRequestComponent::Message(message)) = component.as_deref()
            && message.role == Role::Tool
        {
            let result = self.encode_result(message, output);
            return self.complete_component(result);
        }
        let prefix = match self
            .close_results(output)
            .inspect_err(|_| self.request.poison())?
        {
            EncoderStatus::ComponentFinished { written } => written,
            status => return Ok(status),
        };
        self.encode_component(component, &mut output[prefix..])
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

impl AnthropicRequestEncoder<'_> {
    fn encode_component<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use crate::llm::text::component::Role;
        use TextRequestComponent as C;

        if self.request.check(component.is_some())? {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        if let Some(component) = component.as_deref() {
            let field = Field::try_from(component).inspect_err(|_| {
                self.request.poison();
            })?;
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
            Some(C::Message(message)) if message.role == Role::System => {
                if self.has_system || self.request.messages_started() {
                    self.request.poison();
                    return Err(RequestEncodeError::InvalidState);
                }
                let result = (|| {
                    if message.tool_calls.is_some()
                        || message.tool_call_id.is_some()
                        || message.reasoning.is_some()
                        || message.reasoning_content.is_some()
                        || message.reasoning_details.is_some()
                    {
                        return Err(RequestEncodeError::InvalidState);
                    }
                    let content = message
                        .content
                        .as_ref()
                        .ok_or(RequestEncodeError::InvalidState)?;
                    let value = super::component::ResultOutput::try_from(content)
                        .map_err(|_| RequestEncodeError::InvalidState)?;
                    self.request.encode_value(Some("system"), &value, output)
                })();
                return self.complete_component(result);
            }
            Some(component @ C::Message(_)) => {
                let result = self.encode_message(component, output);
                return self.complete_component(result);
            }
            Some(C::MaxTokens(value)) => {
                JsonToken::ValueNumber(Some("max_tokens"), (*value).into())
            }
            Some(C::Tools(tools)) => {
                let result = self
                    .request
                    .encode_value(Some("tools"), &ToolsOutput(tools), output);
                return self.complete_component(result);
            }
            Some(C::ToolChoice(choice)) if !self.tool_choice_written => {
                let result = if self.parallel.is_some()
                    && matches!(choice, crate::llm::text::component::ToolChoice::None)
                {
                    Err(RequestEncodeError::InvalidState)
                } else {
                    let mut choice = Choice::from(choice);
                    choice.disable_parallel_tool_use = self.parallel.map(|parallel| !parallel);
                    self.request
                        .encode_value(Some("tool_choice"), &choice, output)
                };
                if matches!(result, Ok(EncoderStatus::ComponentFinished { .. })) {
                    self.tool_choice_written = true;
                    self.parallel = None;
                }
                return self.complete_component(result);
            }
            Some(C::ParallelToolCalls(parallel))
                if !self.tool_choice_written && self.parallel.is_none() =>
            {
                self.parallel = Some(*parallel);
                self.request.clear_field();
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            }
            Some(C::Stop(value)) => {
                let value = StopOutput::try_from(value).map_err(|_| {
                    self.request.poison();
                    RequestEncodeError::InvalidState
                })?;
                let result = self
                    .request
                    .encode_value(Some("stop_sequences"), &value, output);
                return self.complete_component(result);
            }
            Some(C::TopP(value)) => JsonToken::ValueNumber(
                Some("top_p"),
                serde_json::Number::from_f64(*value).ok_or(RequestEncodeError::InvalidState)?,
            ),
            Some(C::TopK(value)) => JsonToken::ValueNumber(Some("top_k"), (*value).into()),
            Some(C::Provider(_) | C::StreamOptions(_)) => {
                self.request.clear_field();
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            }
            Some(C::Reasoning(value)) => {
                if self.output_config_written && value.effort.is_some() {
                    self.request.poison();
                    return Err(RequestEncodeError::InvalidState);
                }
                self.reasoning_effort = self.reasoning_effort.or(value.effort);
                if value.enabled.is_some() || value.max_tokens.is_some() {
                    let mut settings = *value;
                    if self.reasoning_effort.is_some() {
                        settings.max_tokens = None;
                    }
                    let result = self.request.encode_value(
                        Some("thinking"),
                        &Thinking::from(&settings),
                        output,
                    );
                    return self.complete_component(result);
                }
                self.request.clear_field();
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            }
            Some(C::ResponseFormat(value)) if !self.output_config_written => {
                let result = (|| {
                    let format =
                        Format::try_from(value).map_err(|()| RequestEncodeError::InvalidState)?;
                    let effort = self
                        .reasoning_effort
                        .map(Effort::try_from)
                        .transpose()
                        .map_err(|()| RequestEncodeError::InvalidState)?;
                    self.request.encode_value(
                        Some("output_config"),
                        &OutputConfig {
                            effort,
                            format: Some(format),
                        },
                        output,
                    )
                })();
                if matches!(result, Ok(EncoderStatus::ComponentFinished { .. })) {
                    self.output_config_written = true;
                    self.reasoning_effort = None;
                }
                return self.complete_component(result);
            }
            Some(C::Stream(value)) => JsonToken::ValueBoolean(Some("stream"), *value),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Model,
    Messages,
    System,
    MaxTokens,
    Stop,
    Tools,
    ToolChoice,
    ParallelToolCalls,
    TopP,
    TopK,
    Stream,
    Reasoning,
    ResponseFormat,
    Omitted,
}

impl<S> TryFrom<&TextRequestComponent<S>> for Field {
    type Error = RequestEncodeError;
    fn try_from(component: &TextRequestComponent<S>) -> Result<Self, Self::Error> {
        use crate::llm::text::component::Role;
        use TextRequestComponent as C;
        Ok(match component {
            C::Model(_) => Self::Model,
            C::Message(message) if message.role == Role::System => Self::System,
            C::Message(_) => Self::Messages,
            C::MaxTokens(_) => Self::MaxTokens,
            C::Stop(_) => Self::Stop,
            C::Tools(_) => Self::Tools,
            C::ToolChoice(_) => Self::ToolChoice,
            C::ParallelToolCalls(_) => Self::ParallelToolCalls,
            C::Stream(_) => Self::Stream,
            C::Reasoning(_) => Self::Reasoning,
            C::ResponseFormat(_) => Self::ResponseFormat,
            C::TopP(_) => Self::TopP,
            C::TopK(_) => Self::TopK,
            C::Provider(_) | C::StreamOptions(_) => Self::Omitted,
        })
    }
}

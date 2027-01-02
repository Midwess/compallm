use super::component::{
    BlockOutput, CacheControl, Choice, Effort, Format, MessageOutput, OutputConfig,
    ReasoningOutput, StopOutput, Thinking, ToolsOutput,
};
use super::fallback::{self, WebSearchTool};
use crate::encoder::{Encoder, EncoderStatus};
use crate::json::{JsonEncoder, JsonToken, JsonView};
use crate::llm::text::component::{
    Message, ReasoningEffort, ResponseFormat, Role, Setting, TextRequestComponent, WebSearch,
};
pub use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::encoder::TextRequestEncoder;
use crate::llm::text::request::fallback::{Items, append_tool, own_search, raw};
use crate::llm::text::request::result_group::ResultGroup;
use serde_json::value::RawValue;

/// Anthropic requires an output limit. This is the limit LiteLLM sends when the client sets none.
const DEFAULT_MAX_TOKENS: u32 = 4096;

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
    reasoning_effort: Option<ReasoningEffort>,
    implicit_thinking: Option<bool>,
    thinking_written: bool,
    output_config_written: bool,
    parallel: Option<bool>,
    tool_choice_written: bool,
    results: ResultGroup,
    /// Leading system and developer content as one JSON value, held until the next component
    /// because Anthropic takes it all in one field.
    system: Vec<u8>,
    items: Items,
    tools_written: bool,
    search: Option<WebSearch>,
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
            reasoning_effort: configuration.reasoning_effort,
            implicit_thinking: configuration
                .reasoning_effort
                .map(|effort| effort != ReasoningEffort::None),
            thinking_written: false,
            output_config_written: false,
            parallel: None,
            tool_choice_written: false,
            results: ResultGroup::Idle,
            system: Vec::with_capacity(4096),
            items: Items::default(),
            tools_written: false,
            search: None,
        }
    }

    fn encode_message<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: &TextRequestComponent<S>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        let TextRequestComponent::Message(message) = component else {
            return Err(RequestEncodeError::InvalidState);
        };
        let strict = if self.items.active() || !fallback::is_strict(message) {
            None
        } else {
            MessageOutput::try_from(message).ok()
        };
        let status = match strict {
            Some(value) => self.request.encode_message_item(&value, output)?,
            None => {
                if !self.items.active() {
                    self.items.start(fallback::output_turn(message)?);
                }
                self.items.write(&mut self.request, output)?
            }
        };
        self.has_messages |= matches!(status, EncoderStatus::ComponentFinished { .. });
        Ok(status)
    }

    /// Writes the held system content before the first component that is not system content.
    fn write_system<S: AsRef<str>>(
        &mut self,
        next: Option<&TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        if self.system.is_empty() || next.is_some_and(is_system) {
            return Ok(EncoderStatus::ComponentFinished { written: 0 });
        }
        self.request.set_field(Field::System)?;
        let system =
            std::str::from_utf8(&self.system).map_err(|_| RequestEncodeError::InvalidState)?;
        let status =
            self.request
                .encode_value(Some("system"), &JsonView::from_validated(system), output)?;
        if matches!(status, EncoderStatus::ComponentFinished { .. }) {
            self.system.clear();
            self.request.clear_field();
        }
        Ok(status)
    }

    fn complete_component(
        &mut self,
        result: Result<EncoderStatus, RequestEncodeError>,
    ) -> Result<EncoderStatus, RequestEncodeError> {
        if matches!(&result, Ok(EncoderStatus::ComponentFinished { .. })) {
            self.has_model |= self.request.field() == Some(Field::Model);
            self.has_token_limit |= self.request.field() == Some(Field::MaxTokens);
        }
        self.request.complete_component(&result);
        result
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        if self.request.field().is_some() || !self.has_model || !self.has_messages {
            return Err(RequestEncodeError::Incomplete);
        }
        self.request.start_finalizing();
        let mut written = 0;
        if !self.has_token_limit {
            match self.request.encode_value(
                Some("max_tokens"),
                &DEFAULT_MAX_TOKENS,
                &mut output[written..],
            )? {
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.has_token_limit = true;
                }
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        }
        if let Some(search) = &self.search {
            match self.request.encode_value(
                Some("tools"),
                &[WebSearchTool::from(search)],
                &mut output[written..],
            )? {
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.search = None;
                }
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        }
        if !self.thinking_written
            && let Some(enabled) = self.implicit_thinking
        {
            let thinking = Thinking::from(&crate::llm::text::component::Reasoning {
                enabled: Some(enabled),
                ..Default::default()
            });
            match self
                .request
                .encode_value(Some("thinking"), &thinking, &mut output[written..])?
            {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.thinking_written = true;
                }
                EncoderStatus::Finished { .. } => return Err(RequestEncodeError::InvalidState),
            }
        }
        if let Some(effort) = self
            .reasoning_effort
            .filter(|_| self.implicit_thinking != Some(false))
        {
            let value =
                ReasoningOutput::try_from(effort).map_err(|_| RequestEncodeError::InvalidState)?;
            match self.request.encode_value(
                Some("output_config"),
                &value,
                &mut output[written..],
            )? {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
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
        let system = match self
            .write_system(component.as_deref(), output)
            .inspect_err(|_| self.request.poison())?
        {
            EncoderStatus::ComponentFinished { written } => written,
            status => return Ok(status),
        };
        self.encode_after_system(component, &mut output[system..])
            .map(|status| match status {
                EncoderStatus::NeedOutput { written } => EncoderStatus::NeedOutput {
                    written: system + written,
                },
                EncoderStatus::ComponentFinished { written } => EncoderStatus::ComponentFinished {
                    written: system + written,
                },
                EncoderStatus::Finished { written } => EncoderStatus::Finished {
                    written: system + written,
                },
            })
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.request.finish()
    }
}

fn is_system<S>(component: &TextRequestComponent<S>) -> bool {
    matches!(
        component,
        TextRequestComponent::Message(Message {
            role: Role::System | Role::Developer,
            ..
        })
    )
}

/// Adds one system value, a string or an array of text blocks, to those already held.
fn hold_system(
    held: &mut Vec<u8>,
    value: &impl serde::Serialize,
) -> Result<(), RequestEncodeError> {
    #[derive(serde::Serialize)]
    struct TextBlock<'a> {
        #[serde(rename = "type")]
        kind: &'static str,
        text: &'a RawValue,
    }
    fn blocks(system: &str) -> Result<Vec<Box<RawValue>>, RequestEncodeError> {
        if system.starts_with('[') {
            return serde_json::from_str(system).map_err(|_| RequestEncodeError::InvalidState);
        }
        let text = serde_json::from_str(system).map_err(|_| RequestEncodeError::InvalidState)?;
        Ok(vec![raw(&TextBlock { kind: "text", text })?])
    }
    if held.is_empty() {
        serde_json::to_writer(&mut *held, value).map_err(|_| RequestEncodeError::InvalidState)?;
        if held == b"\"\"" || held == b"[]" {
            held.clear();
        }
        return Ok(());
    }
    let first = std::str::from_utf8(held).map_err(|_| RequestEncodeError::InvalidState)?;
    let next = raw(value)?;
    if next.get() == "\"\"" {
        return Ok(());
    }
    let mut all = blocks(first)?;
    all.extend(blocks(next.get())?);
    held.clear();
    serde_json::to_writer(held, &all).map_err(|_| RequestEncodeError::InvalidState)
}

impl AnthropicRequestEncoder<'_> {
    fn encode_after_system<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        if let Some(TextRequestComponent::Message(message)) = component.as_deref()
            && message.role == Role::Tool
        {
            let result = match BlockOutput::tool_result(message) {
                Ok(block) => self
                    .results
                    .append(&mut self.request, "content", &block, output),
                Err(_) => fallback::output_result(message).and_then(|block| {
                    self.results
                        .append(&mut self.request, "content", &block, output)
                }),
            };
            self.has_messages |= matches!(result, Ok(EncoderStatus::ComponentFinished { .. }));
            return self.complete_component(result);
        }
        let prefix = match self
            .results
            .close(&mut self.request, output)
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

    fn encode_component<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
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
            // Anthropic has no system role inside the conversation for most models, so later
            // system messages are sent as user turns.
            Some(C::Message(message))
                if matches!(message.role, Role::System | Role::Developer)
                    && !self.request.messages_started() =>
            {
                let strict = message
                    .content
                    .as_ref()
                    .and_then(|content| super::component::ResultOutput::try_from(content).ok());
                let result = match strict {
                    Some(value) => hold_system(&mut self.system, &value),
                    None => crate::llm::text::request::fallback::Plain::try_from(message)
                        .and_then(|plain| hold_system(&mut self.system, &plain.text())),
                }
                .map(|()| EncoderStatus::ComponentFinished { written: 0 });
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
                let tools = ToolsOutput(tools);
                let result = match &self.search {
                    None => self.request.encode_value(Some("tools"), &tools, output),
                    Some(search) => append_tool(&tools, &WebSearchTool::from(search))
                        .and_then(|tools| self.request.encode_value(Some("tools"), &tools, output)),
                };
                if matches!(result, Ok(EncoderStatus::ComponentFinished { .. })) {
                    self.tools_written = true;
                    self.search = None;
                }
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
            Some(
                C::Provider(_)
                | C::StreamOptions(_)
                | C::PreviousResponseId(_)
                | C::PreviousCompletionId(_)
                | C::Store(_)
                | C::Include(_)
                | C::ConversationId(_)
                | C::ResponseFormat(ResponseFormat::Text)
                | C::Omitted,
            ) => {
                self.request.clear_field();
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            }
            Some(C::Setting(setting)) => {
                let result = match setting {
                    Setting::Temperature(value) => {
                        self.request
                            .encode_value(Some("temperature"), value, output)
                    }
                    Setting::User(user) if !identifies_person(user.as_ref()) => {
                        #[derive(serde::Serialize)]
                        struct Metadata<'a> {
                            user_id: &'a str,
                        }
                        self.request.encode_value(
                            Some("metadata"),
                            &Metadata {
                                user_id: user.as_ref(),
                            },
                            output,
                        )
                    }
                    Setting::WebSearch(search) if !self.tools_written => {
                        self.search = Some(own_search(search));
                        Ok(EncoderStatus::ComponentFinished { written: 0 })
                    }
                    Setting::WebSearch(_) => Err(RequestEncodeError::InvalidState),
                    _ => Ok(EncoderStatus::ComponentFinished { written: 0 }),
                };
                return self.complete_component(result);
            }
            Some(C::AnthropicCacheControl(value)) => {
                let result = self.request.encode_value(
                    Some("cache_control"),
                    &CacheControl::from(*value),
                    output,
                );
                return self.complete_component(result);
            }
            Some(C::Reasoning(value)) => {
                if self.output_config_written && value.effort.is_some() {
                    self.request.poison();
                    return Err(RequestEncodeError::InvalidState);
                }
                self.reasoning_effort = self.reasoning_effort.or(value.effort);
                if value.disabled() {
                    self.implicit_thinking = Some(false);
                } else if self.implicit_thinking.is_none() && self.reasoning_effort.is_some() {
                    self.implicit_thinking = Some(true);
                }
                if value.enabled.is_some()
                    || value.max_tokens.is_some()
                    || value.between_tools
                    || value.display.is_some()
                {
                    let mut settings = *value;
                    if settings.disabled() {
                        settings.enabled = Some(false);
                    }
                    if self.reasoning_effort.is_some() {
                        settings.max_tokens = None;
                    }
                    let result = self.request.encode_value(
                        Some("thinking"),
                        &Thinking::from(&settings),
                        output,
                    );
                    self.thinking_written |=
                        matches!(result, Ok(EncoderStatus::ComponentFinished { .. }));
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
                        .filter(|_| self.implicit_thinking != Some(false))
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

/// Anthropic forbids email addresses and phone numbers as user IDs.
fn identifies_person(user: &str) -> bool {
    user.contains('@')
        || (user.bytes().filter(u8::is_ascii_digit).count() >= 7
            && user
                .bytes()
                .all(|byte| byte.is_ascii_digit() || b"+-(). ".contains(&byte)))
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
    CacheControl,
    Setting,
    Omitted,
}

impl<S> TryFrom<&TextRequestComponent<S>> for Field {
    type Error = RequestEncodeError;
    fn try_from(component: &TextRequestComponent<S>) -> Result<Self, Self::Error> {
        use TextRequestComponent as C;
        Ok(match component {
            C::Model(_) => Self::Model,
            C::Message(_) => Self::Messages,
            C::MaxTokens(_) => Self::MaxTokens,
            C::Stop(_) => Self::Stop,
            C::Tools(_) => Self::Tools,
            C::ToolChoice(_) => Self::ToolChoice,
            C::ParallelToolCalls(_) => Self::ParallelToolCalls,
            C::Stream(_) => Self::Stream,
            C::Reasoning(_) => Self::Reasoning,
            C::AnthropicCacheControl(_) => Self::CacheControl,
            C::ResponseFormat(_) => Self::ResponseFormat,
            C::TopP(_) => Self::TopP,
            C::TopK(_) => Self::TopK,
            C::Provider(_)
            | C::StreamOptions(_)
            | C::PreviousResponseId(_)
            | C::PreviousCompletionId(_)
            | C::Store(_)
            | C::Include(_)
            | C::ConversationId(_)
            | C::Omitted => Self::Omitted,
            C::Setting(_) => Self::Setting,
        })
    }
}

use super::component::{
    ChoiceOutput, EffortWire, MessageOutput, ReasoningOutput, TextOutput, ToolsOutput,
};
use super::fallback;
use crate::encoder::{Encoder, EncoderStatus};
use crate::json::{JsonEncoder, JsonToken, JsonView};
use crate::llm::text::component::{Content, Setting, TextRequestComponent, WebSearch};
pub use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::encoder::TextRequestEncoder;
use crate::llm::text::request::fallback::{Items, append_tool, member, openai_setting, own_search};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenAIResponseRequestEncoderConfiguration<'model> {
    pub model: Option<&'model str>,
    pub reasoning_effort: Option<crate::llm::text::component::ReasoningEffort>,
}

#[derive(Debug)]
pub struct OpenAIResponseRequestEncoder<'model> {
    model: Option<&'model str>,
    request: TextRequestEncoder<Field>,
    message_index: usize,
    has_model: bool,
    has_messages: bool,
    reasoning_effort: Option<crate::llm::text::component::ReasoningEffort>,
    reasoning_written: bool,
    instructions_written: bool,
    continuation_written: Option<Field>,
    tools_written: bool,
    text_written: bool,
    search: Option<WebSearch>,
    verbosity: Option<String>,
    items: Items,
}

impl<'model> OpenAIResponseRequestEncoder<'model> {
    pub fn new(
        json: JsonEncoder,
        configuration: OpenAIResponseRequestEncoderConfiguration<'model>,
    ) -> Self {
        Self {
            request: TextRequestEncoder::new(json, Field::Messages, "input"),
            message_index: 0,
            model: configuration.model,
            has_model: false,
            has_messages: false,
            reasoning_effort: configuration.reasoning_effort,
            reasoning_written: false,
            instructions_written: false,
            continuation_written: None,
            tools_written: false,
            text_written: false,
            search: None,
            verbosity: None,
            items: Items::default(),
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
        if self.items.active() {
            let status = self.items.write(&mut self.request, output)?;
            self.has_messages |= matches!(status, EncoderStatus::ComponentFinished { .. });
            return Ok(status);
        }
        let reasoning = MessageOutput::reasoning_output(message);
        let prefix = usize::from(matches!(reasoning, Ok(Some(_))));
        let count = MessageOutput::item_count(message) + prefix;
        let strict = message.reasoning.is_none()
            && message.reasoning_content.is_none()
            && reasoning.is_ok()
            && count != 0
            && !has_files(message)
            && (prefix..count)
                .all(|index| MessageOutput::try_from((message, index - prefix)).is_ok());
        if !strict {
            self.items.start(fallback::output_items(message)?);
            let status = self.items.write(&mut self.request, output)?;
            self.has_messages |= matches!(status, EncoderStatus::ComponentFinished { .. });
            return Ok(status);
        }
        let reasoning = reasoning.map_err(|_| RequestEncodeError::InvalidState)?;
        let mut written = match self.request.prepare_messages(output)? {
            EncoderStatus::ComponentFinished { written } => written,
            status => return Ok(status),
        };
        loop {
            let status = if self.message_index == 0
                && let Some(value) = &reasoning
            {
                self.request
                    .encode_value(None, value, &mut output[written..])?
            } else {
                let value = MessageOutput::try_from((message, self.message_index - prefix))
                    .map_err(|_| RequestEncodeError::InvalidState)?;
                self.request
                    .encode_value(None, &value, &mut output[written..])?
            };
            match status {
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.message_index += 1;
                }
                _ => return Err(RequestEncodeError::InvalidState),
            }
            if self.message_index == count {
                self.message_index = 0;
                self.has_messages = true;
                return Ok(EncoderStatus::ComponentFinished { written });
            }
        }
    }

    fn complete_component(
        &mut self,
        result: Result<EncoderStatus, RequestEncodeError>,
    ) -> Result<EncoderStatus, RequestEncodeError> {
        if matches!(&result, Ok(EncoderStatus::ComponentFinished { .. })) {
            if let field @ Some(Field::PreviousResponseId | Field::Conversation) =
                self.request.field()
            {
                self.continuation_written = field;
            }
            self.has_model |= self.request.field() == Some(Field::Model);
            self.reasoning_written |= self.request.field() == Some(Field::Reasoning);
        }
        self.request.complete_component(&result);
        result
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        if self.request.field().is_some()
            || !self.has_model
            || (!self.has_messages && self.continuation_written != Some(Field::Conversation))
        {
            return Err(RequestEncodeError::Incomplete);
        }
        self.request.start_finalizing();
        let mut written = match self.request.prepare_output(output)? {
            EncoderStatus::ComponentFinished { written } => written,
            status => return Ok(status),
        };
        if !self.reasoning_written
            && let Some(effort) = self.reasoning_effort
        {
            let name = EffortWire::name(effort).ok_or_else(|| {
                self.request.poison();
                RequestEncodeError::InvalidState
            })?;
            let value = ReasoningOutput { effort: name };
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
                _ => return Err(RequestEncodeError::InvalidState),
            }
        }
        if let Some(search) = &self.search {
            match self.request.encode_value(
                Some("tools"),
                &[SearchTool::from(search)],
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
                _ => return Err(RequestEncodeError::InvalidState),
            }
        }
        if let Some(verbosity) = &self.verbosity {
            #[derive(serde::Serialize)]
            struct Text<'a> {
                verbosity: &'a str,
            }
            match self.request.encode_value(
                Some("text"),
                &Text { verbosity },
                &mut output[written..],
            )? {
                EncoderStatus::ComponentFinished { written: count } => {
                    written += count;
                    self.verbosity = None;
                }
                EncoderStatus::NeedOutput { written: count } => {
                    return Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    });
                }
                _ => return Err(RequestEncodeError::InvalidState),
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
    for OpenAIResponseRequestEncoder<'_>
{
    type Error = RequestEncodeError;

    fn next(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        use crate::llm::text::component::ToolChoice;
        use TextRequestComponent as C;

        if self.request.check(component.is_some())? {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        if let Some(component) = component.as_deref() {
            let field = if matches!(component, C::Message(message) if message.role == crate::llm::text::component::Role::System && matches!(message.content, Some(Content::Text(_))))
                && !self.instructions_written
                && !self.request.messages_started()
            {
                Some(Field::Instructions)
            } else {
                Field::for_component(component)
            };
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
                    C::PreviousResponseId(id) | C::ConversationId(id)
                        if id.as_ref().is_empty() || self.continuation_written.is_some() =>
                    {
                        self.request.poison();
                        return Err(RequestEncodeError::InvalidState);
                    }
                    C::MaxTokens(0) => {
                        self.request.poison();
                        return Err(RequestEncodeError::InvalidState);
                    }
                    C::Include(value)
                        if !super::component::IncludeInput::is_include_array(value.borrowed()) =>
                    {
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
            Some(C::PreviousResponseId(id)) => {
                JsonToken::ValueString(Some("previous_response_id"), id.as_ref())
            }
            Some(C::ConversationId(id)) => {
                JsonToken::ValueString(Some("conversation"), id.as_ref())
            }
            Some(C::Store(value)) => JsonToken::ValueBoolean(Some("store"), *value),
            Some(C::Include(value)) => {
                let result = self.request.encode_value(Some("include"), value, output);
                return self.complete_component(result);
            }
            Some(C::Model(value)) => {
                JsonToken::ValueString(Some("model"), self.model.unwrap_or_else(|| value.as_ref()))
            }
            Some(C::Message(message)) if self.request.field() == Some(Field::Instructions) => {
                use crate::llm::text::component::Content;
                let result = match &message.content {
                    Some(Content::Text(text))
                        if message.tool_calls.is_none()
                            && message.tool_call_id.is_none()
                            && message.reasoning.is_none()
                            && message.reasoning_content.is_none()
                            && message.reasoning_details.is_none() =>
                    {
                        self.request.encode_token(
                            &mut JsonToken::ValueString(Some("instructions"), text.as_ref()),
                            output,
                        )
                    }
                    _ => Err(RequestEncodeError::InvalidState),
                };
                if matches!(result, Ok(EncoderStatus::ComponentFinished { .. })) {
                    self.instructions_written = true;
                }
                return self.complete_component(result);
            }
            Some(component @ C::Message(_)) => {
                let result = self.encode_message(component, output);
                return self.complete_component(result);
            }
            Some(component @ C::Tools(_)) => {
                let tools = ToolsOutput(match component {
                    C::Tools(value) => value,
                    _ => unreachable!(),
                });
                let result = match &self.search {
                    None => self.request.encode_value(Some("tools"), &tools, output),
                    Some(search) => append_tool(&tools, &SearchTool::from(search))
                        .and_then(|tools| self.request.encode_value(Some("tools"), &tools, output)),
                };
                if matches!(result, Ok(EncoderStatus::ComponentFinished { .. })) {
                    self.tools_written = true;
                    self.search = None;
                }
                return self.complete_component(result);
            }
            Some(C::ToolChoice(choice)) => JsonToken::ValueString(
                Some("tool_choice"),
                match choice {
                    ToolChoice::Auto => "auto",
                    ToolChoice::None => "none",
                    ToolChoice::Required => "required",
                    ToolChoice::Function(_) => {
                        let result = self.request.encode_value(
                            Some("tool_choice"),
                            &ChoiceOutput::from(choice),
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
                JsonToken::ValueNumber(Some("max_output_tokens"), (*value).into())
            }
            Some(C::Reasoning(value)) if value.between_tools => {
                self.request.clear_field();
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            }
            Some(C::Reasoning(value)) => {
                self.reasoning_effort = self.reasoning_effort.or(value.openai_effort());
                if let Some(effort) = self.reasoning_effort {
                    let name = EffortWire::name(effort).ok_or_else(|| {
                        self.request.poison();
                        RequestEncodeError::InvalidState
                    })?;
                    let value = ReasoningOutput { effort: name };
                    let result = self.request.encode_value(Some("reasoning"), &value, output);
                    return self.complete_component(result);
                }
                self.request.clear_field();
                return Ok(EncoderStatus::ComponentFinished { written: 0 });
            }
            Some(C::TopP(value)) => JsonToken::ValueNumber(
                Some("top_p"),
                serde_json::Number::from_f64(*value).ok_or(RequestEncodeError::InvalidState)?,
            ),
            Some(C::ResponseFormat(value)) => {
                let text = TextOutput::from(value).with_verbosity(self.verbosity.as_deref());
                let result = self.request.encode_value(Some("text"), &text, output);
                if matches!(result, Ok(EncoderStatus::ComponentFinished { .. })) {
                    self.text_written = true;
                    self.verbosity = None;
                }
                return self.complete_component(result);
            }
            Some(C::Stream(value)) => JsonToken::ValueBoolean(Some("stream"), *value),
            Some(C::Setting(setting)) => {
                let result = match setting {
                    Setting::WebSearch(search) if !self.tools_written => {
                        self.search = Some(own_search(search));
                        Ok(EncoderStatus::ComponentFinished { written: 0 })
                    }
                    Setting::WebSearch(_) => Err(RequestEncodeError::InvalidState),
                    // `text` holds both settings and can be written only once.
                    Setting::Verbosity(value) if !self.text_written => {
                        self.verbosity = Some(value.as_ref().to_owned());
                        Ok(EncoderStatus::ComponentFinished { written: 0 })
                    }
                    setting => match openai_setting(setting) {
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

    fn finish(self) -> Result<(), Self::Error> {
        self.request.finish()
    }
}

fn has_files<S>(message: &crate::llm::text::component::Message<S>) -> bool {
    use crate::llm::text::component::ObjectMessage as Part;
    let parts = match &message.content {
        Some(Content::Array(parts)) => parts.as_slice(),
        Some(Content::Object(part)) => std::slice::from_ref(part),
        _ => &[],
    };
    parts
        .iter()
        .any(|part| !matches!(part, Part::Text { .. } | Part::Image { .. }))
}

#[derive(serde::Serialize)]
struct SearchTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    search_context_size: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_location: Option<SearchLocation<'a>>,
}

#[derive(serde::Serialize)]
struct SearchLocation<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    city: Option<JsonView<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<JsonView<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    country: Option<JsonView<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timezone: Option<JsonView<&'a str>>,
}

impl<'a> From<&'a WebSearch> for SearchTool<'a> {
    fn from(search: &'a WebSearch) -> Self {
        Self {
            kind: "web_search",
            search_context_size: search.context_size.as_deref(),
            user_location: search.location.as_ref().map(|location| {
                let location = location.borrowed();
                SearchLocation {
                    kind: "approximate",
                    city: member(location, "city"),
                    region: member(location, "region"),
                    country: member(location, "country"),
                    timezone: member(location, "timezone"),
                }
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Model,
    Instructions,
    PreviousResponseId,
    Conversation,
    Store,
    Include,
    Messages,
    Tools,
    ToolChoice,
    ParallelToolCalls,
    MaxTokens,
    Reasoning,
    TopP,
    ResponseFormat,
    Stream,
    Setting,
}

impl Field {
    fn for_component<S>(component: &TextRequestComponent<S>) -> Option<Self> {
        use TextRequestComponent as C;
        Some(match component {
            C::Model(_) => Self::Model,
            C::PreviousResponseId(_) => Self::PreviousResponseId,
            C::ConversationId(_) => Self::Conversation,
            C::Store(_) => Self::Store,
            C::Include(_) => Self::Include,
            C::Message(_) => Self::Messages,
            C::Tools(_) => Self::Tools,
            C::ToolChoice(_) => Self::ToolChoice,
            C::ParallelToolCalls(_) => Self::ParallelToolCalls,
            C::MaxTokens(_) => Self::MaxTokens,
            C::Reasoning(_) => Self::Reasoning,
            C::TopP(_) => Self::TopP,
            C::ResponseFormat(_) => Self::ResponseFormat,
            C::Stream(_) => Self::Stream,
            C::Setting(_) => Self::Setting,
            _ => return None,
        })
    }
}

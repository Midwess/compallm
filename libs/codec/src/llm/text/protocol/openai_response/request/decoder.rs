use super::component::{
    EffortWire, FunctionChoice, MessageInput, ReasoningInput, ResponseTools, TextInput,
};
use super::fallback;
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::{ArrayProjection, JsonDecoder, JsonToken};
use crate::llm::text::component::{
    Collection, Content, Message, Reasoning, Role, TextRequestComponent, ToolChoice,
};
use crate::llm::text::request::decoder::{CaptureMode, Ready, RequestStep, TextRequestDecoder};
use crate::llm::text::request::fallback::{Replay, scalar};

#[derive(Clone, Copy, Debug)]
enum Field {
    Messages,
    Tools,
    ResponseFormat,
    Reasoning,
    ToolChoice,
    Include,
    Conversation,
    Extra,
}

#[derive(Debug)]
pub struct OpenAIResponseRequestDecoder {
    request: TextRequestDecoder<Field>,
    have_token_limit: bool,
    have_model: bool,
    have_messages: bool,
    have_instructions: bool,
    have_continuation: bool,
    have_conversation: bool,
    replayed_instructions: bool,
    replay: Replay,
    extra: String,
}

impl OpenAIResponseRequestDecoder {
    pub fn new(json: JsonDecoder) -> Self {
        Self {
            request: TextRequestDecoder::new(json),
            have_token_limit: false,
            have_model: false,
            have_messages: false,
            have_instructions: false,
            have_continuation: false,
            have_conversation: false,
            replayed_instructions: false,
            replay: Replay::default(),
            extra: String::new(),
        }
    }

    /// Consumes `instructions` without returning them, for callers that replay them earlier.
    pub fn with_replayed_instructions(mut self) -> Self {
        self.replayed_instructions = true;
        self
    }
}

impl Decoder for OpenAIResponseRequestDecoder {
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
                    if !self.have_model || (!self.have_messages && !self.have_conversation) {
                        return Err(DecoderError::InvalidInput(
                            "model and input or conversation are required",
                        ));
                    }
                }
                RequestStep::Value(field) => break (Ready::Value(field), source),
                RequestStep::Token => {
                    let field = match self.request.current(source)? {
                        JsonToken::ArrayStart(Some(key)) => match key {
                            "input" => Field::Messages,
                            "tools" => Field::Tools,
                            "include" => Field::Include,
                            key => {
                                key.clone_into(&mut self.extra);
                                Field::Extra
                            }
                        },
                        JsonToken::ObjectStart(Some(key)) => match key {
                            "text" => Field::ResponseFormat,
                            "conversation" => Field::Conversation,
                            "reasoning" => Field::Reasoning,
                            "tool_choice" => Field::ToolChoice,
                            key => {
                                key.clone_into(&mut self.extra);
                                Field::Extra
                            }
                        },
                        _ => {
                            if matches!(
                                self.request.current(source)?,
                                JsonToken::ValueNull(Some(key)) if !matches!(key, "model" | "input")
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
                    JsonToken::ValueString(Some("previous_response_id"), id)
                        if !id.is_empty() && !self.have_continuation =>
                    {
                        self.have_continuation = true;
                        C::PreviousResponseId(id)
                    }
                    JsonToken::ValueString(Some("previous_response_id"), _) => {
                        return Err(DecoderError::InvalidInput(
                            "invalid or conflicting Responses continuation",
                        ));
                    }
                    JsonToken::ValueString(Some("conversation"), id)
                        if !id.is_empty() && !self.have_continuation =>
                    {
                        self.have_continuation = true;
                        self.have_conversation = true;
                        C::ConversationId(id)
                    }
                    JsonToken::ValueString(Some("conversation"), _) => {
                        return Err(DecoderError::InvalidInput(
                            "invalid or conflicting Responses continuation",
                        ));
                    }
                    JsonToken::ValueBoolean(Some("store"), value) => C::Store(value),
                    JsonToken::ValueString(Some("instructions"), _)
                        if self.replayed_instructions =>
                    {
                        C::Omitted
                    }
                    JsonToken::ValueString(Some("instructions"), text)
                        if !self.have_messages && !self.have_instructions =>
                    {
                        self.have_instructions = true;
                        C::Message(Message {
                            role: Role::System,
                            content: Some(Content::Text(text)),
                            tool_calls: None,
                            tool_call_id: None,
                            reasoning: None,
                            reasoning_content: None,
                            reasoning_details: None,
                        })
                    }
                    JsonToken::ValueString(Some("input"), text) => {
                        self.have_messages = true;
                        C::Message(Message {
                            role: Role::User,
                            content: Some(Content::Text(text)),
                            tool_calls: None,
                            tool_call_id: None,
                            reasoning: None,
                            reasoning_content: None,
                            reasoning_details: None,
                        })
                    }
                    JsonToken::ValueString(Some("tool_choice"), value) => {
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
                    JsonToken::ValueNumber(Some("max_output_tokens"), value) => {
                        if self.have_token_limit {
                            return Err(DecoderError::InvalidInput("conflicting token limits"));
                        }
                        let value = value
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|value| *value > 0)
                            .ok_or(DecoderError::InvalidInput("invalid token limit"))?;
                        self.have_token_limit = true;
                        C::MaxTokens(value)
                    }
                    JsonToken::ValueNumber(Some("top_p"), value) => {
                        let value = value
                            .as_f64()
                            .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
                            .ok_or(DecoderError::InvalidInput("invalid top_p"))?;
                        C::TopP(value)
                    }
                    JsonToken::ValueString(Some("model"), _) => {
                        return Err(DecoderError::InvalidInput("invalid request text"));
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
                Field::Include => C::Include(
                    json.deserialize_current::<super::component::IncludeInput<'_>>(source)?
                        .0,
                ),
                Field::Conversation => {
                    let value = json
                        .deserialize_current::<super::component::ConversationInput<'_>>(source)?;
                    if value.id.is_empty() || self.have_continuation {
                        return Err(DecoderError::InvalidInput(
                            "invalid or conflicting Responses continuation",
                        ));
                    }
                    self.have_continuation = true;
                    self.have_conversation = true;
                    C::ConversationId(value.id)
                }
                Field::Messages => {
                    self.have_messages = true;
                    let strict = json
                        .deserialize_current::<MessageInput<'_>>(source)
                        .and_then(|value| {
                            let reasoning_source = if value.needs_reasoning_source() {
                                Some(
                                    json.deserialize_current::<crate::json::JsonObjectView<'_>>(
                                        source,
                                    )?
                                    .0,
                                )
                            } else {
                                None
                            };
                            value
                                .into_message(reasoning_source)
                                .map_err(DecoderError::InvalidInput)
                        });
                    match strict {
                        Ok(message) => C::Message(message),
                        Err(_) => self.replay.start(fallback::item(json.captured(source)?)?),
                    }
                }
                Field::Tools => match json.deserialize_current::<ResponseTools<'_>>(source) {
                    Ok(tools) => C::Tools(match tools.0 {
                        Collection::View(view) => {
                            Collection::View(view.projected(ArrayProjection::ResponsesTools))
                        }
                        tools => tools,
                    }),
                    Err(_) => self
                        .replay
                        .start(fallback::field("tools", json.captured(source)?)?),
                },
                Field::ResponseFormat => {
                    match json
                        .deserialize_current::<TextInput<'_>>(source)
                        .and_then(|value| value.try_into().map_err(DecoderError::InvalidInput))
                    {
                        Ok(format) => C::ResponseFormat(format),
                        Err(_) => self
                            .replay
                            .start(fallback::field("text", json.captured(source)?)?),
                    }
                }
                Field::Reasoning => {
                    match json
                        .deserialize_current::<ReasoningInput<'_>>(source)
                        .ok()
                        .and_then(|value| EffortWire::parse(value.effort))
                    {
                        Some(effort) => C::Reasoning(Reasoning {
                            effort: Some(effort),
                            ..Default::default()
                        }),
                        None => self
                            .replay
                            .start(fallback::field("reasoning", json.captured(source)?)?),
                    }
                }
                Field::ToolChoice => match json.deserialize_current::<FunctionChoice<'_>>(source) {
                    Ok(choice) => C::ToolChoice(choice.into()),
                    Err(_) => self
                        .replay
                        .start(fallback::field("tool_choice", json.captured(source)?)?),
                },
                Field::Extra if self.replayed_instructions && self.extra == "instructions" => {
                    C::Omitted
                }
                Field::Extra => self
                    .replay
                    .start(fallback::field(&self.extra, json.captured(source)?)?),
            },
        };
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

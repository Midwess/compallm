use super::component::{
    Calls, ContentOutput, GenerationConfig, InstructionOutput, Scalars, Tool, ToolConfig,
    ToolResultOutput,
};
use crate::encoder::{Encoder, EncoderStatus};
use crate::json::JsonEncoder;
use crate::llm::text::component::{ReasoningEffort, ResponseFormat, Role, TextRequestComponent};
pub use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::encoder::TextRequestEncoder;
use crate::llm::text::request::result_group::ResultGroup;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeminiRequestEncoderConfiguration<'model> {
    pub model: Option<&'model str>,
    pub reasoning_effort: Option<ReasoningEffort>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Contents,
    Instruction,
    Tools,
    ToolConfig,
}

#[derive(Debug)]
pub struct GeminiRequestEncoder<'model> {
    request: TextRequestEncoder<Field>,
    configuration: GeminiRequestEncoderConfiguration<'model>,
    have_model: bool,
    have_contents: bool,
    have_instruction: bool,
    have_tools: bool,
    have_tool_config: bool,
    generation: Scalars,
    have_stop: bool,
    stop_buffer: Vec<u8>,
    format: Option<GenerationFormat>,
    schema_buffer: Vec<u8>,
    generation_written: bool,
    calls: Option<Calls>,
    results: ResultGroup,
}

#[derive(Clone, Copy, Debug)]
enum GenerationFormat {
    Text,
    JsonObject,
    JsonSchema,
}

impl<'model> GeminiRequestEncoder<'model> {
    pub fn new(
        json: JsonEncoder,
        configuration: GeminiRequestEncoderConfiguration<'model>,
    ) -> Self {
        Self {
            request: TextRequestEncoder::new(json, Field::Contents, "contents"),
            configuration,
            have_model: false,
            have_contents: false,
            have_instruction: false,
            have_tools: false,
            have_tool_config: false,
            generation: Scalars::default(),
            have_stop: false,
            stop_buffer: vec![0; 4096],
            format: None,
            schema_buffer: vec![0; 4096],
            generation_written: false,
            calls: Some(Calls::default()),
            results: ResultGroup::Idle,
        }
    }

    /// Selects the model for the endpoint URL. The request body omits it.
    pub fn model<'a>(&'a self, source: &'a str) -> &'a str {
        self.configuration.model.unwrap_or(source)
    }

    pub fn finish(self) -> Result<(), RequestEncodeError> {
        self.request.finish()
    }

    fn encode<S: AsRef<str>>(
        &mut self,
        component: Option<&TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use TextRequestComponent as C;
        if self.request.check(component.is_some())? {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        if let Some(C::Message(message)) = component
            && message.role == Role::Tool
        {
            // The result output only borrows the call table until it has been read.
            let mut calls = self.calls.take().ok_or(RequestEncodeError::InvalidState)?;
            let result = (|| {
                let (block, index) = ToolResultOutput::new(message, &calls)
                    .map_err(|_| RequestEncodeError::InvalidState)?;
                let status = self
                    .results
                    .append(&mut self.request, "parts", &block, output)?;
                if matches!(status, EncoderStatus::ComponentFinished { .. }) {
                    calls.consume(index);
                    self.have_contents = true;
                }
                Ok(status)
            })();
            self.calls = Some(calls);
            return result;
        }
        let prefix = match self.results.close(&mut self.request, output)? {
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

    fn encode_component<S: AsRef<str>>(
        &mut self,
        component: Option<&TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use TextRequestComponent as C;
        match component {
            Some(
                C::ParallelToolCalls(_)
                | C::Provider(_)
                | C::Stream(_)
                | C::StreamOptions(_)
                | C::PreviousResponseId(_)
                | C::PreviousCompletionId(_)
                | C::Store(_)
                | C::Include(_)
                | C::ConversationId(_)
                | C::AnthropicCacheControl(_),
            ) if self.request.field().is_none() => {
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Model(model))
                if self.request.field().is_none()
                    && !self.have_model
                    && !self.model(model.as_ref()).is_empty() =>
            {
                self.have_model = true;
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Reasoning(value)) if value.between_tools => {
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Reasoning(value))
                if self.can_set_generation() && self.generation.reasoning.is_none() =>
            {
                self.generation.reasoning = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::MaxTokens(value))
                if *value > 0
                    && self.can_set_generation()
                    && self.generation.max_output_tokens.is_none() =>
            {
                self.generation.max_output_tokens = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::TopP(value))
                if (0.0..=1.0).contains(value)
                    && self.can_set_generation()
                    && self.generation.top_p.is_none() =>
            {
                self.generation.top_p = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::TopK(value))
                if self.can_set_generation() && self.generation.top_k.is_none() =>
            {
                self.generation.top_k = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Stop(stop)) if self.can_set_generation() && !self.have_stop => {
                crate::llm::text::component::Stop::retain_stops(stop, &mut self.stop_buffer, 5)?;
                self.have_stop = true;
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::ResponseFormat(format))
                if self.can_set_generation() && self.format.is_none() =>
            {
                self.format = Some(match format {
                    ResponseFormat::Text => GenerationFormat::Text,
                    ResponseFormat::JsonObject => GenerationFormat::JsonObject,
                    ResponseFormat::JsonSchema(schema)
                        if schema.strict != Some(false)
                            && schema.schema.borrowed().members().is_some() =>
                    {
                        self.schema_buffer.clear();
                        self.schema_buffer
                            .extend_from_slice(schema.schema.as_ref().as_bytes());
                        GenerationFormat::JsonSchema
                    }
                    _ => return Err(RequestEncodeError::InvalidState),
                });
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::ToolChoice(choice)) if !self.have_tool_config => {
                let config =
                    ToolConfig::try_from(choice).map_err(|()| RequestEncodeError::InvalidState)?;
                self.request.set_field(Field::ToolConfig)?;
                let status = self
                    .request
                    .encode_value(Some("toolConfig"), &config, output)?;
                self.have_tool_config = matches!(status, EncoderStatus::ComponentFinished { .. });
                Ok(status)
            }
            Some(C::Tools(tools)) if !self.have_tools => {
                if tools.is_empty() && self.request.field().is_none() {
                    self.have_tools = true;
                    return Ok(EncoderStatus::ComponentFinished { written: 0 });
                }
                let tool = Tool::new(tools);
                self.request.set_field(Field::Tools)?;
                let status = self.request.encode_value(Some("tools"), &[tool], output)?;
                self.have_tools = matches!(status, EncoderStatus::ComponentFinished { .. });
                Ok(status)
            }
            Some(C::Message(message)) if message.role == Role::System => {
                if self.have_instruction || self.request.messages_started() {
                    if self.request.field().is_some() {
                        return Err(RequestEncodeError::InvalidState);
                    }
                    return Ok(EncoderStatus::ComponentFinished { written: 0 });
                }
                let value = InstructionOutput::try_from(message)
                    .map_err(|()| RequestEncodeError::InvalidState)?;
                self.request.set_field(Field::Instruction)?;
                let result =
                    self.request
                        .encode_value(Some("systemInstruction"), &value, output)?;
                self.have_instruction = matches!(result, EncoderStatus::ComponentFinished { .. });
                Ok(result)
            }
            Some(C::Message(message)) => {
                let value = ContentOutput::try_from(message)
                    .map_err(|()| RequestEncodeError::InvalidState)?;
                self.request.set_field(Field::Contents)?;
                let written = match self.request.prepare_messages(output)? {
                    EncoderStatus::ComponentFinished { written } => written,
                    status => return Ok(status),
                };
                match self
                    .request
                    .encode_value(None, &value, &mut output[written..])?
                {
                    EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    }),
                    EncoderStatus::ComponentFinished { written: count } => {
                        if let Some(calls) = &message.tool_calls {
                            use super::super::parts::Call;
                            use crate::llm::text::component::Collection;
                            let mut register = |(name, id, _)| {
                                self.calls
                                    .as_mut()
                                    .ok_or(RequestEncodeError::InvalidState)?
                                    .register(id, name)
                                    .map_err(|_| RequestEncodeError::InvalidState)?;
                                Ok::<_, RequestEncodeError>(())
                            };
                            match calls {
                                Collection::Single(call) => register(Call::call_descriptor(call))?,
                                Collection::Owned(calls) => {
                                    for call in calls {
                                        register(Call::call_descriptor(call))?;
                                    }
                                }
                                Collection::View(view) => {
                                    let view = view.borrowed();
                                    for call in
                                        view.items().ok_or(RequestEncodeError::InvalidState)?
                                    {
                                        register(
                                            Call::borrowed_call(view.projection(), call)
                                                .map_err(|_| RequestEncodeError::InvalidState)?,
                                        )?;
                                    }
                                }
                            }
                        }
                        self.have_contents = true;
                        Ok(EncoderStatus::ComponentFinished {
                            written: written + count,
                        })
                    }
                    EncoderStatus::Finished { .. } => Err(RequestEncodeError::InvalidState),
                }
            }
            None if self.request.field().is_none() && self.have_model && self.have_contents => {
                self.finalize(output)
            }
            None => Err(RequestEncodeError::Incomplete),
            _ => Err(RequestEncodeError::InvalidState),
        }
    }

    fn can_set_generation(&self) -> bool {
        !self.generation_written && self.request.field().is_none()
    }

    fn write_generation(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        if let Some(effort) = self.configuration.reasoning_effort {
            let mut reasoning = self.generation.reasoning.unwrap_or_default();
            reasoning.effort = Some(effort);
            reasoning.enabled = None;
            reasoning.max_tokens = None;
            self.generation.reasoning = Some(reasoning);
        }
        let format = match self.format {
            None => None,
            Some(GenerationFormat::Text) => Some(ResponseFormat::Text),
            Some(GenerationFormat::JsonObject) => Some(ResponseFormat::JsonObject),
            Some(GenerationFormat::JsonSchema) => Some(ResponseFormat::JsonSchema(
                crate::llm::text::component::JsonSchema {
                    name: "response",
                    description: None,
                    strict: None,
                    schema: crate::json::JsonView::from_validated(
                        std::str::from_utf8(&self.schema_buffer)
                            .map_err(|_| RequestEncodeError::InvalidState)?,
                    ),
                },
            )),
        };
        let mut config = GenerationConfig::try_from((&self.generation, format.as_ref()))?;
        if self.have_stop && !self.stop_buffer.is_empty() {
            let text = std::str::from_utf8(&self.stop_buffer)
                .map_err(|_| RequestEncodeError::InvalidState)?;
            config.stop_sequences = Some(crate::json::JsonView::from_validated(text));
        }
        let result = if config.empty() {
            EncoderStatus::ComponentFinished { written: 0 }
        } else {
            self.request
                .encode_value(Some("generationConfig"), &config, output)?
        };
        self.generation_written = matches!(result, EncoderStatus::ComponentFinished { .. });
        Ok(result)
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, RequestEncodeError> {
        self.request.start_finalizing();
        let written = if !self.generation_written {
            match self.write_generation(output)? {
                EncoderStatus::ComponentFinished { written } => written,
                status => return Ok(status),
            }
        } else {
            0
        };
        match self.request.close(&mut output[written..])? {
            EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                written: written + count,
            }),
            EncoderStatus::Finished { written: count } => Ok(EncoderStatus::Finished {
                written: written + count,
            }),
            EncoderStatus::ComponentFinished { .. } => Err(RequestEncodeError::InvalidState),
        }
    }
}

impl<S: AsRef<str>> Encoder<TextRequestComponent<S>> for GeminiRequestEncoder<'_> {
    type Error = RequestEncodeError;

    fn next(
        &mut self,
        component: Option<&mut TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        let result = self.encode(component.as_deref(), output);
        self.request.complete_component(&result);
        result
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.request.finish()
    }
}

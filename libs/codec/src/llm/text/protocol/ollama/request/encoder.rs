use super::component::{Calls, MessageOutput, Options, Thinking};
use crate::encoder::{Encoder, EncoderStatus};
use crate::json::{JsonEncoder, JsonToken};
use crate::llm::text::component::{ResponseFormat, TextRequestComponent};
pub use crate::llm::text::request::encoder::RequestEncodeError;
use crate::llm::text::request::encoder::TextRequestEncoder;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OllamaRequestEncoderConfiguration<'model> {
    pub model: Option<&'model str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Model,
    Messages,
    Tools,
    Thinking,
    Format,
}

#[derive(Debug)]
pub struct OllamaRequestEncoder<'model> {
    request: TextRequestEncoder<Field>,
    model_override: Option<&'model str>,
    model: bool,
    messages: bool,
    stream: Option<bool>,
    calls: Calls,
    tools: bool,
    think: bool,
    format: bool,
    options: Options<'static>,
    stop_buffer: Vec<u8>,
    text_buffer: String,
    stop: bool,
    options_written: bool,
}

impl<'model> OllamaRequestEncoder<'model> {
    pub fn new(
        json: JsonEncoder,
        configuration: OllamaRequestEncoderConfiguration<'model>,
    ) -> Self {
        Self {
            request: TextRequestEncoder::new(json, Field::Messages, "messages"),
            model_override: configuration.model,
            model: false,
            messages: false,
            stream: None,
            calls: Calls::default(),
            tools: false,
            think: false,
            format: false,
            options: Options::default(),
            stop_buffer: vec![0; 4096],
            text_buffer: "\0".repeat(4096),
            stop: false,
            options_written: false,
        }
    }

    pub fn finish(self) -> Result<(), RequestEncodeError> {
        self.request.finish()
    }

    fn encode<S: serde::Serialize + AsRef<str>>(
        &mut self,
        component: Option<&TextRequestComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, RequestEncodeError> {
        use TextRequestComponent as C;
        if self.request.check(component.is_some())? {
            return Ok(EncoderStatus::Finished { written: 0 });
        }
        match component {
            Some(C::Model(source)) if !self.model => {
                let model = self.model_override.unwrap_or_else(|| source.as_ref());
                if model.is_empty() {
                    return Err(RequestEncodeError::InvalidState);
                }
                self.request.set_field(Field::Model)?;
                let status = self
                    .request
                    .encode_token(&mut JsonToken::ValueString(Some("model"), model), output)?;
                self.model = matches!(status, EncoderStatus::ComponentFinished { .. });
                Ok(status)
            }
            Some(C::Tools(tools)) if !self.tools => {
                self.request.set_field(Field::Tools)?;
                let status = self.request.encode_value(
                    Some("tools"),
                    &super::component::ToolsOutput(tools),
                    output,
                )?;
                self.tools = matches!(status, EncoderStatus::ComponentFinished { .. });
                Ok(status)
            }
            Some(C::Message(message)) => {
                let (value, matched) =
                    MessageOutput::new(message, &self.calls, &mut self.text_buffer)
                        .map_err(|_| RequestEncodeError::InvalidState)?;
                self.request.set_field(Field::Messages)?;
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
                        if let Some(index) = matched {
                            self.calls.consume(index);
                        }
                        MessageOutput::remember_calls(message, &mut self.calls)
                            .map_err(|_| RequestEncodeError::InvalidState)?;
                        self.messages = true;
                        Ok(EncoderStatus::ComponentFinished {
                            written: written + count,
                        })
                    }
                    EncoderStatus::Finished { .. } => Err(RequestEncodeError::InvalidState),
                }
            }
            Some(C::Stream(value)) if self.stream.is_none() && self.request.field().is_none() => {
                self.stream = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::MaxTokens(value))
                if self.options.num_predict.is_none() && self.request.field().is_none() =>
            {
                self.options.num_predict = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::TopP(value))
                if self.options.top_p.is_none()
                    && (0.0..=1.0).contains(value)
                    && self.request.field().is_none() =>
            {
                self.options.top_p = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::TopK(value))
                if self.options.top_k.is_none() && self.request.field().is_none() =>
            {
                self.options.top_k = Some(*value);
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Stop(value)) if !self.stop && self.request.field().is_none() => {
                crate::llm::text::component::Stop::retain_stops(
                    value,
                    &mut self.stop_buffer,
                    usize::MAX,
                )?;
                self.stop = true;
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Reasoning(value)) if value.between_tools => {
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(C::Reasoning(value)) if !self.think => {
                if value.enabled.is_none()
                    && value.effort.is_none()
                    && self.request.field().is_none()
                {
                    return Ok(EncoderStatus::ComponentFinished { written: 0 });
                }
                self.request.set_field(Field::Thinking)?;
                let status = self.request.encode_value(
                    Some("think"),
                    &Thinking::try_from(value)?,
                    output,
                )?;
                self.think = matches!(status, EncoderStatus::ComponentFinished { .. });
                Ok(status)
            }
            Some(C::ResponseFormat(value)) if !self.format => {
                self.request.set_field(Field::Format)?;
                let status = match value {
                    ResponseFormat::Text => {
                        self.request.encode_value(Some("format"), &"", output)?
                    }
                    ResponseFormat::JsonObject => {
                        self.request.encode_value(Some("format"), &"json", output)?
                    }
                    ResponseFormat::JsonSchema(schema)
                        if schema.schema.borrowed().members().is_some() =>
                    {
                        self.request
                            .encode_value(Some("format"), &schema.schema, output)?
                    }
                    _ => return Err(RequestEncodeError::InvalidState),
                };
                self.format = matches!(status, EncoderStatus::ComponentFinished { .. });
                Ok(status)
            }
            Some(
                C::ToolChoice(_)
                | C::ParallelToolCalls(_)
                | C::Provider(_)
                | C::StreamOptions(_)
                | C::PreviousResponseId(_)
                | C::PreviousCompletionId(_)
                | C::Store(_)
                | C::Include(_)
                | C::ConversationId(_)
                | C::AnthropicCacheControl(_)
                | C::Setting(_)
                | C::Omitted,
            ) if self.request.field().is_none() => {
                Ok(EncoderStatus::ComponentFinished { written: 0 })
            }
            Some(_) => Err(RequestEncodeError::InvalidState),
            None if self.model && self.messages && self.request.field().is_none() => {
                self.request.start_finalizing();
                let mut written = if let Some(stream) = self.stream {
                    match self.request.encode_token(
                        &mut JsonToken::ValueBoolean(Some("stream"), stream),
                        output,
                    )? {
                        EncoderStatus::ComponentFinished { written } => {
                            self.stream = None;
                            written
                        }
                        status => return Ok(status),
                    }
                } else {
                    0
                };
                if !self.options_written {
                    let mut options = self.options;
                    if self.stop && !self.stop_buffer.is_empty() {
                        let stop = std::str::from_utf8(&self.stop_buffer)
                            .map_err(|_| RequestEncodeError::InvalidState)?;
                        options.stop = Some(crate::json::JsonView::from_validated(stop));
                    }
                    if options.num_predict.is_some()
                        || options.top_p.is_some()
                        || options.top_k.is_some()
                        || options.stop.is_some()
                    {
                        match self.request.encode_value(
                            Some("options"),
                            &options,
                            &mut output[written..],
                        )? {
                            EncoderStatus::ComponentFinished { written: count } => written += count,
                            EncoderStatus::NeedOutput { written: count } => {
                                return Ok(EncoderStatus::NeedOutput {
                                    written: written + count,
                                });
                            }
                            _ => return Err(RequestEncodeError::InvalidState),
                        }
                    }
                    self.options_written = true;
                }
                match self.request.close(&mut output[written..])? {
                    EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                        written: written + count,
                    }),
                    EncoderStatus::Finished { written: count } => Ok(EncoderStatus::Finished {
                        written: written + count,
                    }),
                    EncoderStatus::ComponentFinished { .. } => {
                        Err(RequestEncodeError::InvalidState)
                    }
                }
            }
            None => Err(RequestEncodeError::Incomplete),
        }
    }
}

impl<S: serde::Serialize + AsRef<str>> Encoder<TextRequestComponent<S>>
    for OllamaRequestEncoder<'_>
{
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

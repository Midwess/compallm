use super::component::{Calls, MessageInput, Options, schema_format};
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::{JsonDecoder, JsonToken};
use crate::llm::text::component::{
    Reasoning, ReasoningEffort, ResponseFormat, Stop, TextRequestComponent,
};
use crate::llm::text::request::decoder::{CaptureMode, RequestStep, TextRequestDecoder};

#[derive(Clone, Copy, Debug)]
enum Field {
    Messages,
    Tools,
    Options,
    Format,
}

#[derive(Debug)]
pub struct OllamaRequestDecoder {
    request: TextRequestDecoder<Field>,
    model: bool,
    messages: bool,
    stream: bool,
    tools: bool,
    calls: Calls,
    call_buffer: Vec<u8>,
    pending_options: Options<'static>,
    pending_stop: Option<usize>,
    options: bool,
}

impl OllamaRequestDecoder {
    pub fn new(json: JsonDecoder) -> Self {
        Self {
            request: TextRequestDecoder::new(json),
            model: false,
            messages: false,
            stream: false,
            tools: false,
            calls: Calls::default(),
            call_buffer: vec![0; 4096],
            pending_options: Options::default(),
            pending_stop: None,
            options: false,
        }
    }

    fn next_option(&mut self) -> Option<TextRequestComponent<&'static str>> {
        self.pending_options
            .num_predict
            .take()
            .map(TextRequestComponent::MaxTokens)
            .or_else(|| {
                self.pending_options
                    .top_p
                    .take()
                    .map(TextRequestComponent::TopP)
            })
            .or_else(|| {
                self.pending_options
                    .top_k
                    .take()
                    .map(TextRequestComponent::TopK)
            })
    }
}

impl Decoder for OllamaRequestDecoder {
    type Component<'a> = TextRequestComponent<&'a str>;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use TextRequestComponent as C;
        self.request.begin()?;
        if let Some(option) = self.next_option() {
            self.request.complete();
            return Ok(DecoderStatus::Component(option));
        }
        if let Some(consumed) = self.pending_stop.take() {
            let source = *input;
            *input = source.get(consumed..).ok_or(DecoderError::InvalidState)?;
            let stop = self
                .request
                .deserialize_current::<Options<'_>>(source)?
                .stop
                .ok_or(DecoderError::InvalidState)?;
            self.request.complete();
            return Ok(DecoderStatus::Component(C::Stop(Stop::ArrayView(stop))));
        }
        let (step, source) = loop {
            let (step, source) = self.request.advance(input, eof)?;
            match step {
                RequestStep::NeedInput | RequestStep::Finished => {
                    self.request.complete();
                    return Ok(if matches!(step, RequestStep::Finished) {
                        DecoderStatus::Finished
                    } else {
                        DecoderStatus::NeedInput
                    });
                }
                RequestStep::Closed if !self.model || !self.messages => {
                    return Err(DecoderError::InvalidInput(
                        "model and messages are required",
                    ));
                }
                RequestStep::Closed if !self.stream => {
                    self.request.complete();
                    return Ok(DecoderStatus::Component(C::Stream(true)));
                }
                RequestStep::Closed => continue,
                RequestStep::Value(Field::Options)
                    if self
                        .request
                        .deserialize_current::<Options<'_>>(source)?
                        .is_empty() =>
                {
                    self.options = true;
                    continue;
                }
                RequestStep::Token
                    if matches!(
                        self.request.current(source)?,
                        JsonToken::ArrayStart(Some("messages"))
                    ) && !self.messages =>
                {
                    self.request
                        .enter(Field::Messages, CaptureMode::Items, true)?;
                }
                RequestStep::Token => {
                    let field = match self.request.current(source)? {
                        JsonToken::ArrayStart(Some("tools")) if !self.tools => Field::Tools,
                        JsonToken::ObjectStart(Some("options")) if !self.options => Field::Options,
                        JsonToken::ObjectStart(Some("format")) => Field::Format,
                        _ => break (step, source),
                    };
                    self.request.enter(field, CaptureMode::Value, false)?;
                    if let Some(source) = self.request.advance_opened_value(input, source, eof)? {
                        if matches!(field, Field::Options)
                            && self
                                .request
                                .deserialize_current::<Options<'_>>(source)?
                                .is_empty()
                        {
                            self.options = true;
                            continue;
                        }
                        break (RequestStep::Value(field), source);
                    }
                    self.request.complete();
                    return Ok(DecoderStatus::NeedInput);
                }
                _ => break (step, source),
            }
        };

        let component = match step {
            RequestStep::Value(Field::Options) => {
                self.options = true;
                let options = self.request.deserialize_current::<Options<'_>>(source)?;
                if options
                    .top_p
                    .is_some_and(|value| !(0.0..=1.0).contains(&value))
                {
                    return Err(DecoderError::InvalidInput("invalid Ollama top_p"));
                }
                self.pending_options = Options {
                    num_predict: options.num_predict,
                    top_p: options.top_p,
                    top_k: options.top_k,
                    stop: None,
                };
                let next = self
                    .pending_options
                    .num_predict
                    .take()
                    .map(C::MaxTokens)
                    .or_else(|| self.pending_options.top_p.take().map(C::TopP))
                    .or_else(|| self.pending_options.top_k.take().map(C::TopK));
                if let Some(next) = next {
                    if options.stop.is_some() {
                        self.pending_stop = Some(source.len() - input.len());
                        *input = source;
                    }
                    next
                } else if let Some(stop) = options.stop {
                    C::Stop(Stop::ArrayView(stop))
                } else {
                    return Err(DecoderError::InvalidState);
                }
            }
            RequestStep::Value(Field::Format) => {
                C::ResponseFormat(schema_format(self.request.deserialize_current(source)?))
            }
            RequestStep::Value(Field::Tools) => {
                self.tools = true;
                C::Tools(self.request.deserialize_current::<crate::llm::text::protocol::copenai::request::ChatTools<'_>>(source)?.0)
            }
            RequestStep::Value(Field::Messages) => {
                self.messages = true;
                C::Message(
                    self.request
                        .deserialize_current::<MessageInput<'_>>(source)?
                        .project(&mut self.calls, &mut self.call_buffer)
                        .map_err(DecoderError::InvalidInput)?,
                )
            }
            _ => match self.request.current(source)? {
                JsonToken::ValueString(Some("model"), value)
                    if !self.model && !value.is_empty() =>
                {
                    self.model = true;
                    C::Model(value)
                }
                JsonToken::ValueBoolean(Some("stream"), value) if !self.stream => {
                    self.stream = true;
                    C::Stream(value)
                }
                JsonToken::ValueBoolean(Some("think"), enabled) => C::Reasoning(Reasoning {
                    enabled: Some(enabled),
                    ..Default::default()
                }),
                JsonToken::ValueString(Some("think"), value) => C::Reasoning(Reasoning {
                    effort: Some(match value {
                        "low" => ReasoningEffort::Low,
                        "medium" => ReasoningEffort::Medium,
                        "high" => ReasoningEffort::High,
                        _ => {
                            return Err(DecoderError::InvalidInput(
                                "invalid Ollama thinking level",
                            ));
                        }
                    }),
                    ..Default::default()
                }),
                JsonToken::ValueString(Some("format"), "json") => {
                    C::ResponseFormat(ResponseFormat::JsonObject)
                }
                JsonToken::ValueString(Some("format"), "") => {
                    C::ResponseFormat(ResponseFormat::Text)
                }
                token if matches!(token.key(), Some("model" | "messages" | "stream")) => {
                    return Err(DecoderError::InvalidInput("invalid Ollama request field"));
                }
                _ => return Err(DecoderError::Unsupported("Ollama request field")),
            },
        };
        self.request.complete();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.request.finish()
    }
}

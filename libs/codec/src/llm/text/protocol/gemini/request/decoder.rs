use super::component::{
    Calls, ContentInput, GenerationConfig, InstructionInput, Scalars, ToolConfig, ToolsInput,
};
use super::fallback;
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::{JsonDecoder, JsonToken};
use crate::llm::text::component::TextRequestComponent;
use crate::llm::text::request::decoder::{CaptureMode, RequestStep, TextRequestDecoder};
use crate::llm::text::request::fallback::{Replay, scalar};

#[derive(Clone, Copy, Debug)]
enum Field {
    Contents,
    Instruction,
    Tools,
    ToolConfig,
    GenerationConfig,
    Extra,
}

#[derive(Debug)]
pub struct GeminiRequestDecoder<'model> {
    request: TextRequestDecoder<Field>,
    pending_model: Option<&'model str>,
    have_contents: bool,
    have_instruction: bool,
    have_tools: bool,
    have_tool_config: bool,
    have_generation_config: bool,
    generation: Scalars,
    pending_generation: Option<(usize, bool, bool)>,
    pending_results: Option<(usize, usize, usize)>,
    calls: Calls,
    replayed_instruction: bool,
    replay: Replay,
    extra: String,
}

impl<'model> GeminiRequestDecoder<'model> {
    pub fn new(json: JsonDecoder, model: &'model str) -> Self {
        Self {
            request: TextRequestDecoder::new(json),
            pending_model: Some(model),
            have_contents: false,
            have_instruction: false,
            have_tools: false,
            have_tool_config: false,
            have_generation_config: false,
            generation: Scalars::default(),
            pending_generation: None,
            pending_results: None,
            calls: Calls::default(),
            replayed_instruction: false,
            replay: Replay::default(),
            extra: String::new(),
        }
    }

    /// Consumes `systemInstruction` without returning it, for callers that replay it earlier.
    pub fn with_replayed_instruction(mut self) -> Self {
        self.replayed_instruction = true;
        self
    }

    fn next_generation(generation: &mut Scalars) -> Option<TextRequestComponent<&'static str>> {
        use TextRequestComponent as C;
        generation
            .reasoning
            .take()
            .map(C::Reasoning)
            .or_else(|| generation.max_output_tokens.take().map(C::MaxTokens))
            .or_else(|| generation.top_p.take().map(C::TopP))
            .or_else(|| generation.top_k.take().map(C::TopK))
    }
}

impl Decoder for GeminiRequestDecoder<'_> {
    type Component<'a>
        = TextRequestComponent<&'a str>
    where
        Self: 'a;
    type Error = DecoderError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        self.request.begin()?;
        if !self.replay.is_empty() {
            self.request.complete();
            return Ok(DecoderStatus::Component(self.replay.advance()));
        }
        if let Some((index, count, consumed)) = self.pending_results.take() {
            let source = *input;
            if index + 1 < count {
                self.pending_results = Some((index + 1, count, consumed));
            } else {
                *input = source.get(consumed..).ok_or(DecoderError::InvalidState)?;
            }
            let message = self
                .request
                .deserialize_current::<ContentInput<'_>>(source)?
                .project(&mut self.calls, index)
                .map_err(DecoderError::InvalidInput)?;
            self.request.complete();
            return Ok(DecoderStatus::Component(TextRequestComponent::Message(
                message,
            )));
        }
        if let Some(model) = self.pending_model.take() {
            if model.is_empty() {
                return Err(DecoderError::InvalidInput("model is required"));
            }
            self.request.complete();
            return Ok(DecoderStatus::Component(TextRequestComponent::Model(model)));
        }
        if let Some(value) = Self::next_generation(&mut self.generation) {
            self.request.complete();
            return Ok(DecoderStatus::Component(value));
        }
        if let Some((consumed, stop, format)) = self.pending_generation.take() {
            let source = *input;
            if stop && format {
                self.pending_generation = Some((consumed, false, true));
            } else {
                *input = source.get(consumed..).ok_or(DecoderError::InvalidState)?;
            }
            let config = self
                .request
                .deserialize_current::<GenerationConfig<'_>>(source)?;
            if stop {
                let stop = config.stop_sequences.ok_or(DecoderError::InvalidState)?;
                self.request.complete();
                return Ok(DecoderStatus::Component(TextRequestComponent::Stop(
                    crate::llm::text::component::Stop::ArrayView(stop),
                )));
            }
            let (_, format) = config.try_into().map_err(DecoderError::InvalidInput)?;
            self.request.complete();
            return Ok(DecoderStatus::Component(
                TextRequestComponent::ResponseFormat(format.ok_or(DecoderError::InvalidState)?),
            ));
        }
        let (field, source) = loop {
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
                RequestStep::Closed if !self.have_contents => {
                    return Err(DecoderError::InvalidInput("contents are required"));
                }
                RequestStep::Closed => {}
                RequestStep::Value(field) => break (field, source),
                RequestStep::Token => match self.request.current(source)? {
                    JsonToken::ArrayStart(Some("contents")) if !self.have_contents => {
                        self.request
                            .enter(Field::Contents, CaptureMode::Items, true)?;
                    }
                    JsonToken::ArrayStart(Some("tools")) if !self.have_tools => {
                        self.request
                            .enter(Field::Tools, CaptureMode::Value, false)?;
                        if let Some(source) =
                            self.request.advance_opened_value(input, source, eof)?
                        {
                            break (Field::Tools, source);
                        }
                        self.request.complete();
                        return Ok(DecoderStatus::NeedInput);
                    }
                    JsonToken::ObjectStart(Some("toolConfig")) if !self.have_tool_config => {
                        self.request
                            .enter(Field::ToolConfig, CaptureMode::Value, false)?;
                        if let Some(source) =
                            self.request.advance_opened_value(input, source, eof)?
                        {
                            break (Field::ToolConfig, source);
                        }
                        self.request.complete();
                        return Ok(DecoderStatus::NeedInput);
                    }
                    JsonToken::ObjectStart(Some("generationConfig"))
                        if !self.have_generation_config =>
                    {
                        self.request
                            .enter(Field::GenerationConfig, CaptureMode::Value, false)?;
                        if let Some(source) =
                            self.request.advance_opened_value(input, source, eof)?
                        {
                            break (Field::GenerationConfig, source);
                        }
                        self.request.complete();
                        return Ok(DecoderStatus::NeedInput);
                    }
                    JsonToken::ObjectStart(Some("systemInstruction")) if !self.have_instruction => {
                        self.request
                            .enter(Field::Instruction, CaptureMode::Value, false)?;
                        if let Some(source) =
                            self.request.advance_opened_value(input, source, eof)?
                        {
                            break (Field::Instruction, source);
                        }
                        self.request.complete();
                        return Ok(DecoderStatus::NeedInput);
                    }
                    JsonToken::ArrayStart(Some("contents")) => {
                        return Err(DecoderError::InvalidInput("duplicate contents"));
                    }
                    JsonToken::ArrayStart(Some(key)) | JsonToken::ObjectStart(Some(key)) => {
                        key.clone_into(&mut self.extra);
                        self.request
                            .enter(Field::Extra, CaptureMode::Value, false)?;
                        if let Some(source) =
                            self.request.advance_opened_value(input, source, eof)?
                        {
                            break (Field::Extra, source);
                        }
                        self.request.complete();
                        return Ok(DecoderStatus::NeedInput);
                    }
                    token => {
                        let (key, value) = scalar(&token)
                            .ok_or(DecoderError::Unsupported("Gemini request field"))?;
                        let components = if fallback::field_name(key) == "systemInstruction"
                            && self.replayed_instruction
                        {
                            Vec::new()
                        } else {
                            fallback::field(key, crate::json::JsonView::from_validated(&value))?
                        };
                        self.request.complete();
                        return Ok(DecoderStatus::Component(self.replay.start(components)));
                    }
                },
            }
        };
        let message = match field {
            Field::GenerationConfig => {
                self.have_generation_config = true;
                let strict = self
                    .request
                    .deserialize_current::<GenerationConfig<'_>>(source)
                    .ok()
                    .filter(|config| !config.empty())
                    .and_then(|config| {
                        let stop = config.stop_sequences;
                        config
                            .try_into()
                            .ok()
                            .map(|(scalars, format)| (stop, scalars, format))
                    });
                let Some((stop, scalars, format)) = strict else {
                    let component = self.replay.start(fallback::field(
                        "generationConfig",
                        self.request.captured(source)?,
                    )?);
                    self.request.complete();
                    return Ok(DecoderStatus::Component(component));
                };
                self.generation = scalars;
                let component = if let Some(component) = Self::next_generation(&mut self.generation)
                {
                    if format.is_some() || stop.is_some() {
                        self.pending_generation =
                            Some((source.len() - input.len(), stop.is_some(), format.is_some()));
                        *input = source;
                    }
                    component
                } else if let Some(stop) = stop {
                    if format.is_some() {
                        self.pending_generation = Some((source.len() - input.len(), false, true));
                        *input = source;
                    }
                    TextRequestComponent::Stop(crate::llm::text::component::Stop::ArrayView(stop))
                } else {
                    TextRequestComponent::ResponseFormat(
                        format
                            .ok_or(DecoderError::InvalidInput("empty Gemini generation config"))?,
                    )
                };
                self.request.complete();
                return Ok(DecoderStatus::Component(component));
            }
            Field::ToolConfig => {
                self.have_tool_config = true;
                let component = match self
                    .request
                    .deserialize_current::<ToolConfig<'_>>(source)
                    .and_then(|config| config.try_into().map_err(DecoderError::InvalidInput))
                {
                    Ok(choice) => TextRequestComponent::ToolChoice(choice),
                    Err(_) => self.replay.start(fallback::field(
                        "toolConfig",
                        self.request.captured(source)?,
                    )?),
                };
                self.request.complete();
                return Ok(DecoderStatus::Component(component));
            }
            Field::Tools => {
                if self.have_tools {
                    return Err(DecoderError::Unsupported("multiple Gemini tool groups"));
                }
                self.have_tools = true;
                let component = match self.request.deserialize_current::<ToolsInput<'_>>(source) {
                    Ok(tools) => TextRequestComponent::Tools(tools.0.unwrap_or_else(|| {
                        crate::llm::text::component::Collection::Owned(Vec::new())
                    })),
                    Err(_) => self
                        .replay
                        .start(fallback::field("tools", self.request.captured(source)?)?),
                };
                self.request.complete();
                return Ok(DecoderStatus::Component(component));
            }
            Field::Contents => {
                self.have_contents = true;
                match self.request.deserialize_current::<ContentInput<'_>>(source) {
                    Ok(value) if value.is_projectable() => {
                        let count = value.result_count();
                        if count > 1 {
                            self.pending_results = Some((1, count, source.len() - input.len()));
                            *input = source;
                        }
                        value
                            .project(&mut self.calls, 0)
                            .map_err(DecoderError::InvalidInput)?
                    }
                    _ => {
                        let components =
                            fallback::turn(self.request.captured(source)?, &mut self.calls)?;
                        self.request.complete();
                        return Ok(DecoderStatus::Component(self.replay.start(components)));
                    }
                }
            }
            Field::Instruction => {
                self.have_instruction = true;
                let component = if self.replayed_instruction {
                    TextRequestComponent::Omitted
                } else {
                    match self
                        .request
                        .deserialize_current::<InstructionInput<'_>>(source)
                    {
                        Ok(instruction) => TextRequestComponent::Message(instruction.into()),
                        Err(_) => self.replay.start(fallback::field(
                            "systemInstruction",
                            self.request.captured(source)?,
                        )?),
                    }
                };
                self.request.complete();
                return Ok(DecoderStatus::Component(component));
            }
            Field::Extra => {
                let components = if self.replayed_instruction
                    && fallback::field_name(&self.extra) == "systemInstruction"
                {
                    Vec::new()
                } else {
                    fallback::field(&self.extra, self.request.captured(source)?)?
                };
                self.request.complete();
                return Ok(DecoderStatus::Component(self.replay.start(components)));
            }
        };
        self.request.complete();
        Ok(DecoderStatus::Component(TextRequestComponent::Message(
            message,
        )))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if !self.replay.is_empty()
            || self.pending_generation.is_some()
            || self.pending_results.is_some()
        {
            return Err(DecoderError::IncompleteInput);
        }
        self.request.finish()
    }
}

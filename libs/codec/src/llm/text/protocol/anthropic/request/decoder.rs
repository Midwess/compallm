use super::component::{
    CacheControl, Choice, MessageInput, OutputConfig, Stops, Thinking, ToolsInput, TurnComponent,
};
use super::fallback;
use super::system::{AnthropicSystemLocation, system_message};
use crate::decoder::{Decoder, DecoderError, DecoderStatus};
use crate::json::{JsonDecoder, JsonToken};
use crate::llm::text::component::{Collection, Content, TextRequestComponent};
use crate::llm::text::request::decoder::{CaptureMode, Ready, RequestStep, TextRequestDecoder};
use crate::llm::text::request::fallback::{Replay, scalar};
use std::ops::Range;

#[derive(Clone, Copy, Debug)]
enum Field {
    System,
    Messages,
    Stop,
    Tools,
    ToolChoice,
    Thinking,
    CacheControl,
    OutputConfig,
    Extra,
}

#[derive(Debug, Default)]
struct SystemIndex {
    offset: usize,
    value: Option<Range<usize>>,
    messages_start: Option<usize>,
}

#[derive(Debug)]
enum SystemMode {
    Inline,
    Index(SystemIndex),
    Replayed { skip_depth: usize },
}

#[derive(Debug)]
pub struct AnthropicRequestDecoder {
    request: TextRequestDecoder<Field>,
    system: SystemMode,
    have_token_limit: bool,
    have_model: bool,
    have_messages: bool,
    messages_started: bool,
    have_system: bool,
    pending_messages: Option<(usize, usize, usize)>,
    pending_projection: Option<(Field, usize)>,
    replay: Replay,
    extra: String,
}

impl AnthropicRequestDecoder {
    pub fn new(json: JsonDecoder) -> Self {
        Self {
            request: TextRequestDecoder::new(json),
            system: SystemMode::Inline,
            have_token_limit: false,
            have_model: false,
            have_messages: false,
            messages_started: false,
            have_system: false,
            pending_messages: None,
            pending_projection: None,
            replay: Replay::default(),
            extra: String::new(),
        }
    }

    /// Accept `system` in any field order and record where the caller can replay it.
    /// Components are still decoded in input order; replay controls emission order.
    pub fn with_system_index(mut self) -> Self {
        self.system = SystemMode::Index(SystemIndex::default());
        self
    }

    /// Consume the original system field without emitting it during retained replay.
    pub fn with_replayed_system(mut self) -> Self {
        self.system = SystemMode::Replayed { skip_depth: 0 };
        self
    }

    pub fn system_location(&self) -> Option<AnthropicSystemLocation> {
        let SystemMode::Index(index) = &self.system else {
            return None;
        };
        let value = index.value.as_ref()?;
        Some(AnthropicSystemLocation {
            start: value.start,
            end: value.end,
            messages_start: index.messages_start?,
        })
    }
}

impl Decoder for AnthropicRequestDecoder {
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
        let input_end = match &self.system {
            SystemMode::Index(index) => {
                index
                    .offset
                    .checked_add(input.len())
                    .ok_or(DecoderError::LimitExceeded(
                        "request exceeds addressable length",
                    ))?
            }
            _ => 0,
        };
        let update_offset = |system: &mut SystemMode, remaining: &[u8]| {
            if let SystemMode::Index(index) = system {
                index.offset = input_end - remaining.len();
            }
        };
        if let Some((index, count, consumed)) = self.pending_messages.take() {
            let source = *input;
            if index + 1 < count {
                self.pending_messages = Some((index + 1, count, consumed));
            } else {
                *input = source.get(consumed..).ok_or(DecoderError::InvalidState)?;
            }
            let value = self
                .request
                .deserialize_current_seed(source, TurnComponent(index, false))?;
            let value = if value.has_images() {
                self.request
                    .deserialize_current_seed(source, TurnComponent(index, true))?
            } else {
                value
            };
            let message = value.into_message().map_err(DecoderError::InvalidInput)?;
            update_offset(&mut self.system, input);
            self.request.complete();
            return Ok(DecoderStatus::Component(C::Message(message)));
        }
        // The first component leaves the capture's input suffix in place for the borrowed projection.
        if let Some((field, consumed)) = self.pending_projection.take() {
            let source = *input;
            *input = source.get(consumed..).ok_or(DecoderError::InvalidState)?;
            let component = match field {
                Field::OutputConfig => C::ResponseFormat(
                    self.request
                        .deserialize_current::<OutputConfig<'_>>(source)?
                        .format
                        .ok_or(DecoderError::InvalidState)?
                        .into(),
                ),
                Field::ToolChoice => C::ToolChoice(
                    self.request
                        .deserialize_current::<Choice<'_>>(source)?
                        .try_into()
                        .map_err(DecoderError::InvalidInput)?,
                ),
                _ => return Err(DecoderError::InvalidState),
            };
            update_offset(&mut self.system, input);
            self.request.complete();
            return Ok(DecoderStatus::Component(component));
        }
        let (ready, source) = loop {
            if let SystemMode::Replayed { skip_depth } = &mut self.system
                && *skip_depth != 0
                && !self.request.skip_container(input, eof, skip_depth)?
            {
                self.request.complete();
                return Ok(DecoderStatus::NeedInput);
            }
            let (step, source) = self.request.advance(input, eof)?;
            match step {
                RequestStep::NeedInput => {
                    update_offset(&mut self.system, input);
                    self.request.complete();
                    return Ok(DecoderStatus::NeedInput);
                }
                RequestStep::Finished => {
                    update_offset(&mut self.system, input);
                    self.request.complete();
                    return Ok(DecoderStatus::Finished);
                }
                RequestStep::Closed => {
                    if !self.have_model || !self.have_messages || !self.have_token_limit {
                        return Err(DecoderError::InvalidInput(
                            "model and messages are required",
                        ));
                    }
                }
                RequestStep::Value(field) => break (Ready::Value(field), source),
                RequestStep::Token => {
                    let field = match self.request.current(source)? {
                        JsonToken::ArrayStart(Some(key)) => match key {
                            "system"
                                if !self.have_system
                                    && (!self.messages_started
                                        || !matches!(self.system, SystemMode::Inline)) =>
                            {
                                if let SystemMode::Replayed { skip_depth } = &mut self.system {
                                    self.have_system = true;
                                    *skip_depth = 1;
                                    continue;
                                }
                                Field::System
                            }
                            "messages" => Field::Messages,
                            "stop_sequences" => Field::Stop,
                            "tools" => Field::Tools,
                            key => {
                                key.clone_into(&mut self.extra);
                                Field::Extra
                            }
                        },
                        JsonToken::ObjectStart(Some("tool_choice")) => Field::ToolChoice,
                        JsonToken::ObjectStart(Some("thinking")) => Field::Thinking,
                        JsonToken::ObjectStart(Some("cache_control")) => Field::CacheControl,
                        JsonToken::ObjectStart(Some(key)) if key != "output_config" => {
                            key.clone_into(&mut self.extra);
                            Field::Extra
                        }
                        JsonToken::ValueNull(Some(key))
                            if !matches!(key, "model" | "messages" | "max_tokens") =>
                        {
                            continue;
                        }
                        JsonToken::ValueString(Some("system"), _)
                            if matches!(self.system, SystemMode::Replayed { .. })
                                && !self.have_system =>
                        {
                            self.have_system = true;
                            continue;
                        }
                        JsonToken::ObjectStart(Some("output_config")) => Field::OutputConfig,
                        _ => {
                            break (Ready::Scalar, source);
                        }
                    };
                    let mode = if matches!(field, Field::Messages) {
                        self.messages_started = true;
                        if let SystemMode::Index(index) = &mut self.system {
                            index
                                .messages_start
                                .get_or_insert(input_end - input.len() - 1);
                        }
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
                        update_offset(&mut self.system, input);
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
                        if self.have_model {
                            return Err(DecoderError::InvalidInput("duplicate model"));
                        }
                        C::Model(value)
                    }
                    JsonToken::ValueString(Some("system"), text)
                        if !self.have_system
                            && (!self.messages_started
                                || matches!(self.system, SystemMode::Index(_))) =>
                    {
                        self.have_system = true;
                        if let SystemMode::Index(index) = &mut self.system {
                            let end = input_end - input.len();
                            let start = end
                                .checked_sub(json.current_string_bytes()?)
                                .ok_or(DecoderError::InvalidState)?;
                            index.value = Some(start..end);
                        }
                        system_message(Content::Text(text))
                    }
                    JsonToken::ValueBoolean(Some("stream"), value) => C::Stream(value),
                    JsonToken::ValueNumber(Some("top_p"), value) => C::TopP(
                        value
                            .as_f64()
                            .filter(|v| (0.0..=1.0).contains(v))
                            .ok_or(DecoderError::InvalidInput("invalid top_p"))?,
                    ),
                    JsonToken::ValueNumber(Some("top_k"), value) => C::TopK(
                        value
                            .as_u64()
                            .and_then(|v| u32::try_from(v).ok())
                            .ok_or(DecoderError::InvalidInput("invalid top_k"))?,
                    ),
                    JsonToken::ValueNumber(Some("max_tokens"), value) => {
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
                Field::System => {
                    self.have_system = true;
                    let strict = json
                        .deserialize_current::<super::component::SystemText<'_>>(source)
                        .map(|text| text.0);
                    let view = match &strict {
                        Ok(view) => *view,
                        Err(_) => json.captured(source)?,
                    };
                    if let SystemMode::Index(index) = &mut self.system {
                        let end = input_end - input.len();
                        let start = end
                            .checked_sub(view.as_ref().len())
                            .ok_or(DecoderError::InvalidState)?;
                        index.value = Some(start..end);
                    }
                    match strict {
                        Ok(view) => system_message(Content::TextBlocksView(view)),
                        Err(_) => self.replay.start(fallback::field("system", view)?),
                    }
                }
                Field::OutputConfig => match json.deserialize_current::<OutputConfig<'_>>(source) {
                    Ok(OutputConfig {
                        effort: Some(effort),
                        format,
                    }) => {
                        if format.is_some() {
                            self.pending_projection = Some((field, source.len() - input.len()));
                            *input = source;
                        }
                        C::Reasoning(crate::llm::text::component::Reasoning {
                            effort: Some(effort.into()),
                            ..Default::default()
                        })
                    }
                    Ok(OutputConfig {
                        format: Some(format),
                        ..
                    }) => C::ResponseFormat(format.into()),
                    _ => self
                        .replay
                        .start(fallback::field("output_config", json.captured(source)?)?),
                },
                Field::CacheControl => C::AnthropicCacheControl(
                    json.deserialize_current::<CacheControl>(source)?.into(),
                ),
                Field::Thinking => C::Reasoning(
                    json.deserialize_current::<Thinking>(source)?
                        .try_into()
                        .map_err(DecoderError::InvalidInput)?,
                ),
                Field::Messages => {
                    self.have_messages = true;
                    let strict = json
                        .deserialize_current::<MessageInput<'_>>(source)
                        .and_then(|value| {
                            let count = value.component_count();
                            let value = if value.has_images() {
                                json.deserialize_current_seed(source, TurnComponent(0, true))?
                            } else {
                                value
                            };
                            let message =
                                value.into_message().map_err(DecoderError::InvalidInput)?;
                            Ok((count, message))
                        });
                    match strict {
                        Ok((count, message)) => {
                            if count > 1 {
                                self.pending_messages =
                                    Some((1, count, source.len() - input.len()));
                                *input = source;
                            }
                            C::Message(message)
                        }
                        Err(_) => self.replay.start(fallback::turn(json.captured(source)?)?),
                    }
                }
                Field::Stop => C::Stop(json.deserialize_current::<Stops<'_>>(source)?.0),
                Field::Tools => match json.deserialize_current::<ToolsInput<'_>>(source) {
                    Ok(tools) => C::Tools(Collection::View(
                        tools
                            .0
                            .projected(crate::json::ArrayProjection::AnthropicTools),
                    )),
                    Err(_) => self
                        .replay
                        .start(fallback::field("tools", json.captured(source)?)?),
                },
                Field::Extra => self
                    .replay
                    .start(fallback::field(&self.extra, json.captured(source)?)?),
                Field::ToolChoice => {
                    let choice = json.deserialize_current::<Choice<'_>>(source)?;
                    let parallel = choice.disable_parallel_tool_use.map(|disabled| !disabled);
                    let choice = choice.try_into().map_err(DecoderError::InvalidInput)?;
                    if let Some(parallel) = parallel {
                        self.pending_projection = Some((field, source.len() - input.len()));
                        *input = source;
                        C::ParallelToolCalls(parallel)
                    } else {
                        C::ToolChoice(choice)
                    }
                }
            },
        };
        update_offset(&mut self.system, input);
        self.request.complete();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        if !self.replay.is_empty()
            || self.pending_projection.is_some()
            || self.pending_messages.is_some()
            || matches!(self.system, SystemMode::Replayed { skip_depth: 1.. })
        {
            return Err(DecoderError::IncompleteInput);
        }
        self.request.finish()
    }
}

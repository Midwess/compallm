use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{
    Collection, Content, ResponseScope, Role, TextResponseComponent, ToolCall,
};
use crate::llm::text::response::text::encoder::{ChoiceFinish, Field, TextResponseWriter};
use serde::Serialize;

#[derive(Default)]
pub struct OllamaTextResponseEncoder {
    writer: TextResponseWriter,
    finish_reason: ChoiceFinish,
    pending: Option<Field>,
    position: u8,
    metadata: bool,
    message: bool,
    usage: bool,
    error: bool,
    finishing: bool,
    done_written: bool,
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
struct Assistant<'a, S> {
    role: &'static str,
    content: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Calls<'a, S>>,
}

impl OllamaTextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn finalize(&mut self, output: &mut [u8]) -> Result<EncoderStatus, EncoderError> {
        if self.pending.is_some() || (!self.error && !(self.metadata && self.message)) {
            return Err(EncoderError::IncompleteInput);
        }
        self.finishing = true;
        let mut written = 0;
        if !self.error && !self.done_written {
            if !self
                .writer
                .value(Some("done"), &true, output, &mut written)?
            {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.done_written = true;
        }
        match self.writer.finalize(None, &mut output[written..])? {
            EncoderStatus::NeedOutput { written: count } => Ok(EncoderStatus::NeedOutput {
                written: written + count,
            }),
            EncoderStatus::Finished { written: count } => Ok(EncoderStatus::Finished {
                written: written + count,
            }),
            _ => Err(EncoderError::InvalidState),
        }
    }
}

impl<S: AsRef<str>> Encoder<TextResponseComponent<S>> for OllamaTextResponseEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut TextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        use TextResponseComponent as C;
        if self.writer.failed() {
            return Err(EncoderError::InvalidState);
        }
        let Some(component) = component else {
            return self.finalize(output);
        };
        let field = Field::of(component);
        if self.finishing || self.error || self.pending.is_some_and(|pending| pending != field) {
            return Err(EncoderError::InvalidState);
        }
        if let C::FinishReason {
            scope: ResponseScope::Choice(0),
            normalized,
            native,
        } = component
        {
            if self.message || self.pending.is_some() {
                return Err(EncoderError::InvalidState);
            }
            return self.finish_reason.store(
                0,
                normalized.as_ref().map(AsRef::as_ref),
                native.as_ref().map(AsRef::as_ref),
            );
        }
        match component {
            C::Metadata(value) if !self.metadata => {
                if value.model.as_ref().is_empty() || value.incomplete.is_some() {
                    return Err(EncoderError::InvalidInput(
                        "invalid Ollama response metadata",
                    ));
                }
            }
            C::Choice(value) if !self.message => {
                let message = &value.output.message;
                if value.index != 0
                    || value.output.incomplete
                    || value.output.refusal.is_some()
                    || value.logprobs.is_some()
                    || message.role != Role::Assistant
                    || matches!(message.tool_calls, Some(Collection::View(_)))
                    || message.tool_call_id.is_some()
                    || message.reasoning_details.is_some()
                    || !matches!(
                        message.content,
                        None | Some(Content::Null | Content::Text(_))
                    )
                {
                    return Err(EncoderError::Unsupported("Ollama assistant response"));
                }
            }
            C::Usage(value) if !self.usage => {
                if value.prompt_tokens.checked_add(value.completion_tokens)
                    != Some(value.total_tokens)
                {
                    return Err(EncoderError::InvalidInput(
                        "inconsistent Ollama token usage",
                    ));
                }
            }
            C::Error(_)
                if self.pending.is_some()
                    || (!self.writer.started() && self.finish_reason.index.is_none()) => {}
            _ => return Err(EncoderError::Unsupported("Ollama response component")),
        }
        self.pending = Some(field);
        let mut written = 0;
        if !self.writer.prepare(None, output, &mut written)? {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        let complete = match component {
            C::Metadata(value) => {
                self.writer
                    .value(Some("model"), &value.model.as_ref(), output, &mut written)?
            }
            C::Choice(value) => {
                let message = &value.output.message;
                if self.position == 0 {
                    let wire = Assistant {
                        role: "assistant",
                        content: match &message.content {
                            Some(Content::Text(text)) => text.as_ref(),
                            _ => "",
                        },
                        thinking: message
                            .reasoning_content
                            .as_ref()
                            .or(message.reasoning.as_ref())
                            .map(AsRef::as_ref),
                        tool_calls: match &message.tool_calls {
                            None => None,
                            Some(Collection::Single(call)) => {
                                Some(Calls(std::slice::from_ref(call)))
                            }
                            Some(Collection::Owned(calls)) => Some(Calls(calls)),
                            Some(Collection::View(_)) => {
                                return Err(EncoderError::Unsupported("untyped Ollama tool calls"));
                            }
                        },
                    };
                    if !self
                        .writer
                        .value(Some("message"), &wire, output, &mut written)?
                    {
                        return Ok(EncoderStatus::NeedOutput { written });
                    }
                    self.position = 1;
                }
                let (normalized, native) = self.finish_reason.reasons(0)?;
                let reason = native
                    .or_else(|| value.native_finish_reason.as_ref().map(AsRef::as_ref))
                    .or(normalized)
                    .or_else(|| value.finish_reason.as_ref().map(AsRef::as_ref));
                match reason {
                    Some(reason) => {
                        self.writer
                            .value(Some("done_reason"), &reason, output, &mut written)?
                    }
                    None => true,
                }
            }
            C::Usage(value) => {
                let timing = value.timing;
                for (key, count) in [
                    ("prompt_eval_count", Some(value.prompt_tokens)),
                    ("eval_count", Some(value.completion_tokens)),
                    ("total_duration", timing.total_duration),
                    ("load_duration", timing.load_duration),
                    ("prompt_eval_duration", timing.prompt_eval_duration),
                    ("eval_duration", timing.eval_duration),
                ]
                .into_iter()
                .skip(usize::from(self.position))
                {
                    if let Some(count) = count
                        && !self.writer.value(Some(key), &count, output, &mut written)?
                    {
                        return Ok(EncoderStatus::NeedOutput { written });
                    }
                    self.position += 1;
                }
                true
            }
            C::Error(value) => {
                self.writer
                    .value(Some("error"), &value.message.as_ref(), output, &mut written)?
            }
            _ => return Err(EncoderError::InvalidState),
        };
        if !complete {
            return Ok(EncoderStatus::NeedOutput { written });
        }
        match field {
            Field::Metadata => self.metadata = true,
            Field::Choice => {
                self.message = true;
                self.finish_reason.clear();
            }
            Field::Usage => self.usage = true,
            Field::Error => self.error = true,
            _ => return Err(EncoderError::InvalidState),
        }
        self.position = 0;
        self.pending = None;
        Ok(EncoderStatus::ComponentFinished { written })
    }

    fn finish(self) -> Result<(), EncoderError> {
        self.writer.finish()
    }
}

struct Calls<'a, S>(&'a [ToolCall<S>]);

impl<S: AsRef<str>> Serialize for Calls<'_, S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use serde::ser::{Error, SerializeSeq};
        #[derive(Serialize)]
        struct Call<'a> {
            #[serde(skip_serializing_if = "str::is_empty")]
            id: &'a str,
            function: Function<'a>,
        }
        #[derive(Serialize)]
        struct Function<'a> {
            name: &'a str,
            arguments: crate::json::JsonView<&'a str>,
        }
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for call in self.0 {
            let name = call.function.name.as_ref();
            if name.is_empty() {
                return Err(T::Error::custom("missing tool name"));
            }
            let arguments = crate::json::JsonView::parse_object(call.function.arguments.as_ref())
                .ok_or_else(|| T::Error::custom("expected tool argument object"))?;
            seq.serialize_element(&Call {
                id: call.id.as_ref(),
                function: Function { name, arguments },
            })?;
        }
        seq.end()
    }
}

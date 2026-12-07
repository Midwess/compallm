use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::json::{JsonEncoder, JsonView};
use crate::llm::text::component::{
    Collection, Content, ResponseTiming, Role, SSETextResponseComponent, ToolCallDelta, ToolType,
};
use serde::Serialize;

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Ready,
    Json {
        terminal: bool,
    },
    Newline {
        terminal: bool,
    },
    Terminal,
    Finished,
}

#[derive(Default)]
pub struct OllamaNdjsonResponseEncoder {
    json: JsonEncoder,
    phase: Phase,
}

#[derive(Serialize)]
#[serde(untagged, bound(serialize = "S: AsRef<str>"))]
enum Record<'a, S: AsRef<str>> {
    Chat(Chat<'a, S>),
    Error { error: &'a str },
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
struct Chat<'a, S: AsRef<str>> {
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<Assistant<'a, S>>,
    done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    done_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_eval_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eval_count: Option<u64>,
    #[serde(flatten)]
    timing: Timing,
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
struct Assistant<'a, S: AsRef<str>> {
    role: &'static str,
    content: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<ToolCalls<'a, S>>,
}

#[derive(Serialize)]
#[serde(remote = "ResponseTiming")]
struct TimingWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    total_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    load_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_eval_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eval_duration: Option<u64>,
}

#[derive(Serialize)]
struct Timing(#[serde(with = "TimingWire")] ResponseTiming);

impl From<ResponseTiming> for Timing {
    fn from(value: ResponseTiming) -> Self {
        Self(value)
    }
}

struct ToolCalls<'a, S>(&'a [ToolCallDelta<S>]);

#[derive(Serialize)]
struct Function<'a> {
    index: u32,
    name: &'a str,
    arguments: JsonView<&'a str>,
}

impl<'a, S: AsRef<str>> TryFrom<&'a ToolCallDelta<S>> for Function<'a> {
    type Error = EncoderError;

    fn try_from(call: &'a ToolCallDelta<S>) -> Result<Self, EncoderError> {
        if !matches!(call.kind, None | Some(ToolType::Function))
            || call.id.as_ref().is_some_and(|id| id.as_ref().is_empty())
        {
            return Err(EncoderError::Unsupported(
                "invalid Ollama tool call identity",
            ));
        }
        let name = call
            .name
            .as_ref()
            .map(AsRef::as_ref)
            .filter(|name| !name.is_empty())
            .ok_or(EncoderError::Unsupported(
                "Ollama needs the complete tool call name",
            ))?;
        let arguments = call
            .arguments
            .as_ref()
            .and_then(|value| JsonView::parse_object(value.as_ref()))
            .ok_or(EncoderError::Unsupported(
                "Ollama needs a complete tool argument object",
            ))?;
        Ok(Self {
            index: call.index,
            name,
            arguments,
        })
    }
}

impl<S: AsRef<str>> Serialize for ToolCalls<'_, S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use serde::ser::SerializeSeq;
        #[derive(Serialize)]
        struct Call<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            id: Option<&'a str>,
            function: Function<'a>,
        }
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for call in self.0 {
            let function = Function::try_from(call).map_err(serde::ser::Error::custom)?;
            seq.serialize_element(&Call {
                id: call.id.as_ref().map(AsRef::as_ref),
                function,
            })?;
        }
        seq.end()
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a SSETextResponseComponent<S>> for Record<'a, S> {
    type Error = EncoderError;

    fn try_from(value: &'a SSETextResponseComponent<S>) -> Result<Self, EncoderError> {
        if let Some(error) = value.error() {
            if value.choices().is_some_and(|choices| !choices.is_empty()) || value.usage().is_some()
            {
                return Err(EncoderError::Unsupported(
                    "Ollama error mixed with chat output",
                ));
            }
            return Ok(Self::Error {
                error: error.message.as_ref(),
            });
        }
        let model = value.metadata().model.as_ref();
        if model.is_empty() || value.metadata().incomplete.is_some() {
            return Err(EncoderError::InvalidInput("invalid Ollama stream metadata"));
        }
        let choices = match value.choices() {
            None => &[][..],
            Some(Collection::Single(choice)) => std::slice::from_ref(choice),
            Some(Collection::Owned(choices)) if choices.len() <= 1 => choices,
            _ => {
                return Err(EncoderError::Unsupported(
                    "Ollama accepts one streaming choice",
                ));
            }
        };
        let mut done = matches!(value, SSETextResponseComponent::Completed { .. });
        let mut done_reason = None;
        let mut message = None;
        if let Some(choice) = choices.first() {
            let delta = &choice.output;
            if choice.index != 0
                || choice.logprobs.is_some()
                || !matches!(delta.role, None | Some(Role::Assistant))
                || delta.content_index.is_some()
                || delta.citation.is_some()
                || delta.refusal.is_some()
                || delta.reasoning_details.is_some()
            {
                return Err(EncoderError::Unsupported("Ollama streaming delta"));
            }
            done_reason = choice
                .native_finish_reason
                .as_ref()
                .or(choice.finish_reason.as_ref())
                .map(AsRef::as_ref);
            done |= done_reason.is_some();
            let content = match &delta.content {
                Some(Content::Text(text)) => Some(text.as_ref()),
                None | Some(Content::Null) => None,
                _ => return Err(EncoderError::Unsupported("Ollama streaming content")),
            };
            let thinking = delta
                .reasoning_content
                .as_ref()
                .or(delta.reasoning.as_ref())
                .map(AsRef::as_ref);
            let tool_calls = match &delta.tool_calls {
                None => None,
                Some(Collection::Single(call)) => Some(ToolCalls(std::slice::from_ref(call))),
                Some(Collection::Owned(calls)) => Some(ToolCalls(calls)),
                Some(Collection::View(_)) => {
                    return Err(EncoderError::Unsupported("untyped Ollama tool calls"));
                }
            };
            if let Some(calls) = &tool_calls {
                for call in calls.0 {
                    Function::try_from(call)?;
                }
            }
            if content.is_some() || thinking.is_some() || tool_calls.is_some() || !done {
                message = Some(Assistant {
                    role: "assistant",
                    content: content.unwrap_or_default(),
                    thinking,
                    tool_calls,
                });
            }
        }
        if !done && message.is_none() {
            return Err(EncoderError::Unsupported(
                "Ollama requires a delta or terminal record",
            ));
        }
        let (prompt_eval_count, eval_count) = match value.usage() {
            Some(usage)
                if done
                    && usage.prompt_tokens.checked_add(usage.completion_tokens)
                        == Some(usage.total_tokens) =>
            {
                (Some(usage.prompt_tokens), Some(usage.completion_tokens))
            }
            Some(_) => return Err(EncoderError::InvalidInput("invalid Ollama terminal usage")),
            None => (None, None),
        };
        Ok(Self::Chat(Chat {
            model,
            message,
            done,
            done_reason,
            prompt_eval_count,
            eval_count,
            timing: Timing::from(
                value
                    .usage()
                    .map_or(ResponseTiming::default(), |usage| usage.timing),
            ),
        }))
    }
}

impl OllamaNdjsonResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<S: AsRef<str>> Encoder<SSETextResponseComponent<S>> for OllamaNdjsonResponseEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut SSETextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        use Phase as P;
        let Some(component) = component else {
            if !matches!(self.phase, P::Terminal | P::Finished) {
                return Err(EncoderError::IncompleteInput);
            }
            self.phase = P::Finished;
            return Ok(EncoderStatus::Finished { written: 0 });
        };
        let mut written = 0;
        if !matches!(self.phase, P::Newline { .. }) {
            if matches!(self.phase, P::Terminal | P::Finished) {
                return Err(EncoderError::InvalidState);
            }
            let record = Record::try_from(&*component)?;
            let terminal = match &record {
                Record::Chat(chat) => chat.done,
                Record::Error { .. } => true,
            };
            if matches!(self.phase, P::Json { terminal: pending } if pending != terminal) {
                return Err(EncoderError::InvalidState);
            }
            self.phase = P::Json { terminal };
            match self.json.serialize_next(None, &record, output)? {
                EncoderStatus::NeedOutput { written } => {
                    return Ok(EncoderStatus::NeedOutput { written });
                }
                EncoderStatus::ComponentFinished { written: count } => written = count,
                _ => return Err(EncoderError::InvalidState),
            }
            self.json.reset_document()?;
            self.phase = P::Newline { terminal };
        }
        let P::Newline { terminal } = self.phase else {
            return Err(EncoderError::InvalidState);
        };
        let Some(byte) = output.get_mut(written) else {
            return Ok(EncoderStatus::NeedOutput { written });
        };
        *byte = b'\n';
        self.phase = if terminal { P::Terminal } else { P::Ready };
        Ok(EncoderStatus::ComponentFinished {
            written: written + 1,
        })
    }

    fn finish(self) -> Result<(), EncoderError> {
        if self.phase == Phase::Finished {
            Ok(())
        } else {
            Err(EncoderError::IncompleteInput)
        }
    }
}

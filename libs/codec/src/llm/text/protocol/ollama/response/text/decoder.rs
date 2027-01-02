use super::super::wire::{Assistant, AssistantRole, Calls, Document};
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::{JsonDecodeError, JsonDecoder};
use crate::llm::text::component::{
    Collection, Content, FunctionCall, Message, ResponseChoice, ResponseError, ResponseMessage,
    ResponseMetadata, ResponseScope, ResponseUsage, Role, TextResponseComponent, ToolCall,
    ToolType,
};
use crate::llm::text::response::DecodeState;
use compallm_serde_rules::borrowed::Text;

#[derive(Debug, thiserror::Error)]
pub enum OllamaTextResponseDecodeError {
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
    #[error("invalid Ollama chat response: {0}")]
    Invalid(&'static str),
    #[error("incomplete Ollama chat response")]
    Incomplete,
    #[error("invalid Ollama response decoder state")]
    InvalidState,
}

#[derive(Default)]
enum Phase {
    #[default]
    Capture,
    FinishReason(usize),
    Choice(usize),
    Usage(usize),
    End,
    Finished,
}

#[derive(Default)]
pub struct OllamaTextResponseDecoder {
    json: JsonDecoder,
    phase: Phase,
    state: DecodeState,
}

impl OllamaTextResponseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Decoder for OllamaTextResponseDecoder {
    type Component<'a> = TextResponseComponent<&'a str>;
    type Error = OllamaTextResponseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use OllamaTextResponseDecodeError as E;
        use TextResponseComponent as C;
        self.state.begin(E::InvalidState)?;
        let source = *input;
        let component = match self.phase {
            Phase::Capture => {
                match self.json.advance_value(input, eof)? {
                    DecoderStatus::NeedInput => {
                        self.state.succeeded();
                        return Ok(DecoderStatus::NeedInput);
                    }
                    DecoderStatus::Finished => return Err(E::Incomplete),
                    DecoderStatus::Component(()) => {}
                }
                let body: Document<'_> = self.json.deserialize_current(source)?;
                if let Some(Text(message)) = body.error {
                    if body.message.is_some()
                        || body.done.is_some()
                        || body.done_reason.is_some()
                        || body.prompt_eval_count.is_some()
                        || body.eval_count.is_some()
                        || !body.timing().is_empty()
                    {
                        return Err(E::Invalid("mixed error and success response"));
                    }
                    self.phase = Phase::End;
                    C::Error(ResponseError {
                        code: 500,
                        message,
                        metadata: None,
                    })
                } else {
                    let Text(model) = body
                        .model
                        .filter(|model| !model.0.is_empty())
                        .ok_or(E::Invalid("missing model"))?;
                    if body.done != Some(true) || body.message.is_none() {
                        return Err(E::Invalid("expected a completed assistant message"));
                    }
                    if let (Some(prompt), Some(output)) = (body.prompt_eval_count, body.eval_count)
                    {
                        prompt
                            .checked_add(output)
                            .ok_or(E::Invalid("token count overflow"))?;
                    }
                    let consumed = source.len() - input.len();
                    *input = source;
                    self.phase = if body.done_reason.is_some() {
                        Phase::FinishReason(consumed)
                    } else {
                        Phase::Choice(consumed)
                    };
                    C::Metadata(ResponseMetadata {
                        id: "",
                        model,
                        created: None,
                        provider: None,
                        system_fingerprint: None,
                        service_tier: None,
                        incomplete: None,
                    })
                }
            }
            Phase::FinishReason(consumed) => {
                let body: Document<'_> = self.json.deserialize_current(source)?;
                let Text(reason) = body.done_reason.ok_or(E::InvalidState)?;
                self.phase = Phase::Choice(consumed);
                C::FinishReason {
                    scope: ResponseScope::Choice(0),
                    normalized: Some(Document::normalize_reason(reason)),
                    native: Some(reason),
                }
            }
            Phase::Choice(consumed) => {
                let body: Document<'_> = self.json.deserialize_current(source)?;
                let has_timing = !body.timing().is_empty();
                let Assistant {
                    role: AssistantRole::Assistant,
                    content,
                    thinking,
                    tool_calls,
                } = body.message.ok_or(E::InvalidState)?;
                if body.prompt_eval_count.is_some() || body.eval_count.is_some() || has_timing {
                    self.phase = Phase::Usage(consumed);
                } else {
                    *input = source.get(consumed..).ok_or(E::InvalidState)?;
                    self.phase = Phase::End;
                }
                C::Choice(ResponseChoice {
                    index: 0,
                    finish_reason: None,
                    native_finish_reason: None,
                    logprobs: None,
                    output: ResponseMessage {
                        id: None,
                        incomplete: false,
                        refusal: None,
                        audio: None,
                        annotations: None,
                        gemini_grounding: None,
                        message: Message {
                            role: Role::Assistant,
                            content: Some(Content::Text(content.0)),
                            tool_calls: match tool_calls {
                                Calls::Empty => None,
                                Calls::Single(call) => Some(Collection::Single(
                                    OllamaTextResponseDecoder::project_call(call)?,
                                )),
                                Calls::Multiple(calls) => Some(Collection::Owned(
                                    calls
                                        .into_iter()
                                        .map(Self::project_call)
                                        .collect::<Result<_, _>>()?,
                                )),
                            },
                            tool_call_id: None,
                            reasoning: None,
                            reasoning_content: thinking.map(|text| text.0),
                            reasoning_details: None,
                        },
                    },
                })
            }
            Phase::Usage(consumed) => {
                let body: Document<'_> = self.json.deserialize_current(source)?;
                *input = source.get(consumed..).ok_or(E::InvalidState)?;
                self.phase = Phase::End;
                let prompt_tokens = body.prompt_eval_count.unwrap_or(0);
                let completion_tokens = body.eval_count.unwrap_or(0);
                C::Usage(ResponseUsage {
                    prompt_tokens,
                    completion_tokens,
                    total_tokens: prompt_tokens + completion_tokens,
                    cost: None,
                    is_byok: None,
                    prompt_tokens_details: None,
                    completion_tokens_details: None,
                    timing: Some(Box::new(body.timing())),
                    cost_details: None,
                })
            }
            Phase::End => {
                if input
                    .iter()
                    .any(|byte| !matches!(byte, b' ' | b'\n' | b'\r' | b'\t'))
                {
                    return Err(E::Invalid("trailing JSON data"));
                }
                *input = &[];
                self.state.succeeded();
                return Ok(if eof {
                    self.phase = Phase::Finished;
                    DecoderStatus::Finished
                } else {
                    DecoderStatus::NeedInput
                });
            }
            Phase::Finished => {
                self.state.succeeded();
                return Ok(DecoderStatus::Finished);
            }
        };
        self.state.succeeded();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        use OllamaTextResponseDecodeError as E;
        self.state.finish(
            matches!(self.phase, Phase::Finished),
            E::InvalidState,
            E::Incomplete,
        )
    }
}

impl OllamaTextResponseDecoder {
    fn project_call(
        call: super::super::wire::Call<'_>,
    ) -> Result<ToolCall<&str>, OllamaTextResponseDecodeError> {
        if call.function.arguments.members().is_none() {
            return Err(OllamaTextResponseDecodeError::Invalid(
                "expected tool argument object",
            ));
        }
        Ok(ToolCall {
            id: call.id.map_or("", |id| id.0),
            kind: ToolType::Function,
            function: FunctionCall {
                name: call.function.name,
                arguments: crate::json::JsonArgument::Value(call.function.arguments),
            },
        })
    }
}

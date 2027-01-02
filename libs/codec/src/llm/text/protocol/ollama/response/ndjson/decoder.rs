use super::super::wire::{Call, Calls, Document};
use crate::decoder::{Decoder, DecoderStatus};
use crate::json::{JsonDecodeError, JsonDecoder};
use crate::llm::text::component::{
    Collection, Content, ResponseChoice, ResponseError, ResponseMetadata, ResponseUsage, Role,
    SSETextResponseComponent, TextDelta, ToolCallDelta, ToolType,
};
use crate::llm::text::response::DecodeState;
use compallm_serde_rules::borrowed::Text;

#[derive(Debug, thiserror::Error)]
pub enum OllamaNdjsonResponseDecodeError {
    #[error(transparent)]
    Json(#[from] JsonDecodeError),
    #[error("invalid Ollama stream: {0}")]
    Invalid(&'static str),
    #[error("Ollama stream ended before a terminal record")]
    Incomplete,
    #[error("invalid Ollama stream decoder state")]
    InvalidState,
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Record,
    Partial,
    Delimiter,
    TerminalDelimiter,
    Terminal,
    Finished,
}

#[derive(Default)]
pub struct OllamaNdjsonResponseDecoder {
    json: JsonDecoder,
    state: DecodeState,
    phase: Phase,
    next_call_index: u32,
    seen_calls: bool,
}

impl OllamaNdjsonResponseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Decoder for OllamaNdjsonResponseDecoder {
    type Component<'a> = SSETextResponseComponent<&'a str>;
    type Error = OllamaNdjsonResponseDecodeError;

    fn next<'a, 'input: 'a>(
        &'a mut self,
        input: &mut &'input [u8],
        eof: bool,
    ) -> Result<DecoderStatus<Self::Component<'a>>, Self::Error> {
        use OllamaNdjsonResponseDecodeError as E;
        use Phase as P;
        self.state.begin(E::InvalidState)?;
        if matches!(self.phase, P::Delimiter | P::TerminalDelimiter) {
            let skip = input
                .iter()
                .take_while(|&&byte| matches!(byte, b' ' | b'\t' | b'\r'))
                .count();
            *input = &input[skip..];
            match input.first() {
                Some(b'\n') => *input = &input[1..],
                None if !eof => {
                    self.state.succeeded();
                    return Ok(DecoderStatus::NeedInput);
                }
                None => {}
                _ => return Err(E::Invalid("expected newline after record")),
            }
            self.phase = if self.phase == P::TerminalDelimiter {
                P::Terminal
            } else {
                P::Record
            };
            self.json.reset_document();
        }
        if matches!(self.phase, P::Terminal | P::Finished) {
            if !input.iter().all(u8::is_ascii_whitespace) {
                return Err(E::Invalid("data after terminal record"));
            }
            *input = &[];
            if eof {
                self.phase = P::Finished;
            }
            self.state.succeeded();
            return Ok(if eof {
                DecoderStatus::Finished
            } else {
                DecoderStatus::NeedInput
            });
        }
        if self.phase == P::Record {
            let skip = input
                .iter()
                .take_while(|&&byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
                .count();
            *input = &input[skip..];
        }
        if input.is_empty() {
            if eof {
                return Err(E::Incomplete);
            }
            self.state.succeeded();
            return Ok(DecoderStatus::NeedInput);
        }
        let newline = input.iter().position(|&byte| byte == b'\n');
        let source = &input[..newline.unwrap_or(input.len())];
        let mut record = source;
        let status = self
            .json
            .advance_value(&mut record, eof || newline.is_some())?;
        *input = &input[source.len() - record.len()..];
        match status {
            DecoderStatus::NeedInput if newline.is_none() && !eof => {
                self.phase = P::Partial;
                self.state.succeeded();
                return Ok(DecoderStatus::NeedInput);
            }
            DecoderStatus::Component(()) => {}
            _ => return Err(E::Incomplete),
        }
        let body: Document<'a> = self.json.deserialize_current(source)?;
        let (component, terminal) = OllamaNdjsonResponseDecoder::project(
            body,
            &mut self.next_call_index,
            &mut self.seen_calls,
        )?;
        self.phase = if terminal {
            P::TerminalDelimiter
        } else {
            P::Delimiter
        };
        self.state.succeeded();
        Ok(DecoderStatus::Component(component))
    }

    fn finish(self) -> Result<(), Self::Error> {
        use OllamaNdjsonResponseDecodeError as E;
        self.state.finish(
            self.phase == Phase::Finished,
            E::InvalidState,
            E::Incomplete,
        )
    }
}

impl OllamaNdjsonResponseDecoder {
    fn project<'a>(
        body: Document<'a>,
        next_call_index: &mut u32,
        seen_calls: &mut bool,
    ) -> Result<(SSETextResponseComponent<&'a str>, bool), OllamaNdjsonResponseDecodeError> {
        use OllamaNdjsonResponseDecodeError as E;
        use SSETextResponseComponent as C;
        let metadata = ResponseMetadata {
            id: "",
            model: body.model.as_ref().map_or("", |text| text.0),
            created: None,
            provider: None,
            system_fingerprint: None,
            service_tier: None,
            incomplete: None,
        };
        let timing = body.timing();
        if let Some(Text(message)) = body.error {
            if body.done.is_some()
                || body.message.is_some()
                || !timing.is_empty()
                || body.done_reason.is_some()
                || body.prompt_eval_count.is_some()
                || body.eval_count.is_some()
            {
                return Err(E::Invalid("mixed error and chat record"));
            }
            return Ok((
                C::Error {
                    metadata,
                    choices: Collection::Owned(Vec::new()),
                    usage: None,
                    error: ResponseError {
                        code: 500,
                        message,
                        metadata: None,
                    },
                },
                true,
            ));
        }
        if metadata.model.is_empty() {
            return Err(E::Invalid("missing model"));
        }
        let done = body.done.ok_or(E::Invalid("missing done flag"))?;
        let native = body.done_reason.map(|text| text.0);
        let usage = if body.prompt_eval_count.is_some()
            || body.eval_count.is_some()
            || !timing.is_empty()
        {
            let prompt_tokens = body.prompt_eval_count.unwrap_or(0);
            let completion_tokens = body.eval_count.unwrap_or(0);
            Some(ResponseUsage {
                prompt_tokens,
                completion_tokens,
                total_tokens: prompt_tokens
                    .checked_add(completion_tokens)
                    .ok_or(E::Invalid("token count overflow"))?,
                cost: None,
                is_byok: None,
                prompt_tokens_details: None,
                completion_tokens_details: None,
                timing: Some(Box::new(timing)),
                cost_details: None,
            })
        } else {
            None
        };
        if !done && (native.is_some() || usage.is_some()) {
            return Err(E::Invalid("finish details on nonterminal record"));
        }
        let output = if let Some(message) = body.message {
            let tool_calls = match message.tool_calls {
                Calls::Empty => None,
                Calls::Single(call) => Some(Collection::Single(
                    OllamaNdjsonResponseDecoder::project_call(call, next_call_index)?,
                )),
                Calls::Multiple(calls) => Some(Collection::Owned(
                    calls
                        .into_iter()
                        .map(|call| {
                            OllamaNdjsonResponseDecoder::project_call(call, next_call_index)
                        })
                        .collect::<Result<_, _>>()?,
                )),
            };
            *seen_calls |= tool_calls.is_some();
            TextDelta {
                role: Some(Role::Assistant),
                content: Some(Content::Text(message.content.0)),
                reasoning_content: message.thinking.map(|text| text.0),
                tool_calls,
                ..Default::default()
            }
        } else if done {
            // The last record can leave out the message that every other record has.
            TextDelta {
                role: Some(Role::Assistant),
                content: Some(Content::Text("")),
                ..Default::default()
            }
        } else {
            return Err(E::Invalid("missing assistant message"));
        };
        let choices = Collection::Single(ResponseChoice {
            index: 0,
            output,
            finish_reason: done.then(|| {
                if *seen_calls && matches!(native, None | Some("stop")) {
                    "tool_calls"
                } else {
                    native.map_or("stop", Document::normalize_reason)
                }
            }),
            native_finish_reason: native,
            logprobs: None,
        });
        Ok((
            C::Delta {
                metadata,
                choices,
                usage,
            },
            done,
        ))
    }

    fn project_call<'a>(
        call: Call<'a>,
        next_index: &mut u32,
    ) -> Result<ToolCallDelta<&'a str>, OllamaNdjsonResponseDecodeError> {
        use OllamaNdjsonResponseDecodeError as E;
        let index = call.function.index.unwrap_or(*next_index);
        *next_index = (*next_index).max(
            index
                .checked_add(1)
                .ok_or(E::Invalid("tool call index overflow"))?,
        );
        if call.function.arguments.members().is_none()
            || call.id.as_ref().is_some_and(|id| id.0.is_empty())
        {
            return Err(E::Invalid("invalid Ollama tool call"));
        }
        Ok(ToolCallDelta {
            index,
            id: call.id.map(|id| id.0),
            kind: Some(ToolType::Function),
            name: Some(call.function.name),
            arguments: Some(call.function.arguments.as_str()),
        })
    }
}

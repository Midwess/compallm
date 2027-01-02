use super::super::output::{CallOutput, ErrorRecord, MessageOutput, Record, done_reason};
use crate::encoder::EncoderError;
use crate::llm::text::component::{Content, TextResponseComponent};
use crate::llm::text::response::{
    BufferedEncoder, CompletedResponse, Finish, Output, object_arguments,
};

/// Writes one Ollama chat response after the whole response is known.
#[derive(Default)]
pub struct OllamaTextResponseEncoder {
    output: Output,
    response: CompletedResponse,
}

impl OllamaTextResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn document(&mut self) -> Result<(), EncoderError> {
        let (summary, choices) = self.response.take();
        if let Some(error) = &summary.error {
            return self.output.json(&ErrorRecord {
                error: &error.message,
            });
        }
        let mut metadata = summary.metadata.ok_or(EncoderError::IncompleteInput)?;
        metadata.complete("resp_");
        let choice = match choices.as_slice() {
            [choice] if choice.index == 0 => choice,
            [] => return Err(EncoderError::IncompleteInput),
            _ => return Err(EncoderError::Unsupported("several response choices")),
        };
        let output = &choice.output;
        if output.audio.is_some() {
            return Err(EncoderError::Unsupported("audio output"));
        }
        let text = output
            .message
            .content
            .as_ref()
            .map_or(Ok("".into()), Content::joined_text)?;
        let refusal = output.refusal.as_deref().unwrap_or_default();
        let finish = Finish::of(choice)
            .unwrap_or(Finish::Stop)
            .with_refusal(!refusal.is_empty());
        let mut message = MessageOutput::new(&text, refusal, &output.reasoning()?);
        for call in output.owned_calls()? {
            message.tool_calls.push(CallOutput::new(
                None,
                Some(call.id.as_str()).filter(|id| !id.is_empty()),
                &call.function.name,
                object_arguments(call.function.arguments.as_ref(), Some(finish))?,
            )?);
        }
        self.output.json(&Record {
            model: &metadata.model,
            message: &message,
            done: true,
            done_reason: Some(done_reason(finish, choice.native_finish_reason.as_deref())),
            counts: summary.usage.as_ref().map(Into::into),
        })
    }
}

impl<S: AsRef<str> + Clone> BufferedEncoder<TextResponseComponent<S>>
    for OllamaTextResponseEncoder
{
    fn output(&mut self) -> &mut Output {
        &mut self.output
    }

    fn encode(&mut self, component: &TextResponseComponent<S>) -> Result<(), EncoderError> {
        self.response.push(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.document()
    }
}

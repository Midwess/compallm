use super::super::output::{CallOutput, Counts, ErrorRecord, MessageOutput, Record, done_reason};
use crate::encoder::EncoderError;
use crate::llm::text::component::{ResponseChoice, SSETextResponseComponent, TextDelta};
use crate::llm::text::response::{BufferedEncoder, CallQueue, Finish, Header, Output};

/// Writes one Ollama record per component, with each tool call held until it is whole.
///
/// The last record waits for the end, because it also reports usage.
#[derive(Default)]
pub struct OllamaNdjsonResponseEncoder {
    output: Output,
    header: Header,
    calls: CallQueue,
    refused: bool,
    last: Option<LastRecord>,
    usage: Option<Counts>,
    provider_error: bool,
}

struct LastRecord {
    message: MessageOutput,
    done_reason: &'static str,
}

impl OllamaNdjsonResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn add_calls(
        &mut self,
        message: &mut MessageOutput,
        flush: bool,
        finish: Option<Finish>,
    ) -> Result<(), EncoderError> {
        while let Some(call) = self.calls.next_call(flush) {
            message.tool_calls.push(CallOutput::new(
                Some(call.index),
                (!call.generated_id).then_some(&*call.id),
                &call.name,
                call.object(finish)?,
            )?);
        }
        Ok(())
    }

    fn write(&mut self, message: &MessageOutput) -> Result<(), EncoderError> {
        self.header.start("resp_");
        self.output.json(&Record {
            model: &self.header.metadata().model,
            message,
            done: false,
            done_reason: None,
            counts: None,
        })?;
        self.output.raw(b"\n");
        Ok(())
    }

    fn delta<S: AsRef<str>>(
        &mut self,
        choice: &ResponseChoice<TextDelta<S>, S>,
    ) -> Result<(), EncoderError> {
        let delta = &choice.output;
        delta.require_text()?;
        self.refused |= !delta.refusal().is_empty();
        let finish = Finish::of(choice).map(|finish| finish.with_refusal(self.refused));
        let mut message = MessageOutput::new(&delta.text()?, delta.refusal(), &delta.reasoning()?);
        if !message.is_empty() {
            // Other output ends a call, so its record comes first.
            let mut calls = MessageOutput::new("", "", &[]);
            self.add_calls(&mut calls, true, finish)?;
            if !calls.is_empty() {
                self.write(&calls)?;
            }
        }
        self.calls.push(delta)?;
        self.add_calls(&mut message, finish.is_some(), finish)?;
        if let Some(finish) = finish {
            let native = choice.native_finish_reason.as_ref().map(AsRef::as_ref);
            self.last = Some(LastRecord {
                message,
                done_reason: done_reason(finish, native),
            });
        } else if !message.is_empty() {
            self.write(&message)?;
        }
        Ok(())
    }

    fn component<S: AsRef<str>>(
        &mut self,
        component: &SSETextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        if self.provider_error {
            return Err(EncoderError::InvalidState);
        }
        if let Some(error) = component.error() {
            self.provider_error = true;
            self.output.json(&ErrorRecord {
                error: error.message.as_ref(),
            })?;
            self.output.raw(b"\n");
            return Ok(());
        }
        let metadata = component.metadata();
        self.header.read(metadata);
        if let Some(usage) = component.usage() {
            self.usage = Some(usage.into());
        }
        if let Some(choice) = component.single_choice()? {
            self.delta(choice)?;
        }
        if matches!(component, SSETextResponseComponent::Completed { .. }) && self.last.is_none() {
            let finish = metadata
                .incomplete
                .as_ref()
                .map_or(Finish::Stop, Finish::from)
                .with_refusal(self.refused);
            let mut message = MessageOutput::new("", "", &[]);
            self.add_calls(&mut message, true, Some(finish))?;
            self.last = Some(LastRecord {
                message,
                done_reason: done_reason(finish, None),
            });
        }
        Ok(())
    }

    fn finalize(&mut self) -> Result<(), EncoderError> {
        if self.provider_error {
            return Ok(());
        }
        let last = self.last.take().ok_or(EncoderError::IncompleteInput)?;
        self.header.start("resp_");
        self.output.json(&Record {
            model: &self.header.metadata().model,
            message: &last.message,
            done: true,
            done_reason: Some(last.done_reason),
            counts: self.usage.take(),
        })?;
        self.output.raw(b"\n");
        Ok(())
    }
}

impl<S: AsRef<str>> BufferedEncoder<SSETextResponseComponent<S>> for OllamaNdjsonResponseEncoder {
    fn output(&mut self) -> &mut Output {
        &mut self.output
    }

    fn encode(&mut self, component: &SSETextResponseComponent<S>) -> Result<(), EncoderError> {
        self.component(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.finalize()
    }
}

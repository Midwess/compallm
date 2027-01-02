use super::super::items::{ItemWriter, token_logprobs, with_details};
use super::event::Event;
use crate::encoder::EncoderError;
use crate::llm::text::component::{
    CitationFormat, IncompleteReason, ResponseChoice, ResponseMetadata, ResponseUsage,
    SSETextResponseComponent, TextDelta,
};
use crate::llm::text::response::{
    BufferedEncoder, CallQueue, Finish, Header, Output, StreamCitations,
};

/// Writes Responses events as the components arrive.
pub struct OpenAIResponseSseEncoder {
    writer: ItemWriter,
    header: Header,
    calls: CallQueue,
    citations: StreamCitations,
    finished: bool,
    incomplete: Option<IncompleteReason>,
    usage: Option<ResponseUsage>,
    provider_error: bool,
}

impl Default for OpenAIResponseSseEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAIResponseSseEncoder {
    pub fn new() -> Self {
        Self {
            writer: ItemWriter::streaming(),
            header: Header::default(),
            calls: CallQueue::default(),
            citations: StreamCitations::default(),
            finished: false,
            incomplete: None,
            usage: None,
            provider_error: false,
        }
    }

    fn start(&mut self) -> Result<(), EncoderError> {
        if let Some(metadata) = self.header.start("resp_") {
            self.writer.send(Event::Created(metadata))?;
            self.writer.send(Event::InProgress(metadata))?;
        }
        Ok(())
    }

    fn delta<S: AsRef<str>>(
        &mut self,
        choice: &ResponseChoice<TextDelta<S>, S>,
    ) -> Result<(), EncoderError> {
        let delta = &choice.output;
        delta.require_text()?;
        for citation in self.citations.before(delta) {
            self.writer.cite(&citation)?;
        }
        for detail in delta.reasoning()? {
            self.writer.add_calls(&mut self.calls, true)?;
            self.writer.add_reasoning(&detail)?;
        }
        let text = delta.text()?;
        if !text.is_empty() || !delta.refusal().is_empty() {
            self.writer.add_calls(&mut self.calls, true)?;
        }
        self.writer.add_text(
            delta.content_index,
            &text,
            choice.logprobs.as_ref().and_then(token_logprobs),
        )?;
        let citations = self.citations.add(delta)?;
        match &delta.citation {
            Some(citation) if citation.format == CitationFormat::OpenAIResponses => {
                self.writer
                    .add_annotation(delta.content_index, citation.value.borrowed())?;
            }
            _ => {
                for citation in &citations {
                    self.writer.cite(citation)?;
                }
            }
        }
        self.writer.add_refusal(delta.refusal())?;
        self.calls.push(delta)?;
        self.writer.add_calls(&mut self.calls, false)
    }

    fn component<S: AsRef<str>>(
        &mut self,
        component: &SSETextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        if self.provider_error {
            return Err(EncoderError::InvalidState);
        }
        let metadata: &ResponseMetadata<S> = component.metadata();
        let known = self.header.read(metadata);
        if let Some(error) = component.error() {
            self.provider_error = true;
            return self.writer.send(Event::Error(&error.borrowed()));
        }
        if let Some(usage) = component.usage() {
            let mut usage = usage.borrowed().map_text(str::to_owned);
            if let Some(earlier) = self.usage.take() {
                usage.keep_details(earlier);
            }
            self.usage = Some(usage);
        }
        let choice = component.single_choice()?;
        if known || choice.is_some() {
            self.start()?;
        }
        if let Some(choice) = choice {
            self.delta(choice)?;
            if let Some(finish) = Finish::of(choice) {
                self.finished = true;
                self.incomplete = finish.incomplete();
            }
        }
        if let Some(reason) = &metadata.incomplete {
            self.finished = true;
            self.incomplete = Some(reason.to_owned_reason());
        }
        self.finished |= matches!(component, SSETextResponseComponent::Completed { .. });
        Ok(())
    }

    fn finalize(&mut self) -> Result<(), EncoderError> {
        if self.provider_error {
            return Ok(());
        }
        if !self.finished {
            return Err(EncoderError::IncompleteInput);
        }
        self.start()?;
        for citation in self.citations.last() {
            self.writer.cite(&citation)?;
        }
        self.writer.add_calls(&mut self.calls, true)?;
        self.writer.close(self.incomplete.is_some())?;
        let metadata = ResponseMetadata {
            incomplete: self.incomplete.take(),
            ..self.header.metadata().clone()
        };
        let usage = self.usage.take().map(with_details);
        self.writer.end(&metadata, usage.as_ref())
    }
}

impl<S: AsRef<str>> BufferedEncoder<SSETextResponseComponent<S>> for OpenAIResponseSseEncoder {
    fn output(&mut self) -> &mut Output {
        &mut self.writer.output
    }

    fn encode(&mut self, component: &SSETextResponseComponent<S>) -> Result<(), EncoderError> {
        self.component(component)
    }

    fn end(&mut self) -> Result<(), EncoderError> {
        self.finalize()
    }
}

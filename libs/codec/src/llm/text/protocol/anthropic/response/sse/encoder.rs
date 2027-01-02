use super::super::text::is_hosted_tool_block;
use super::super::wire::StopReason;
use super::component::EventOutput;
use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{
    CitationFormat, ReasoningDetail, ReasoningDetailContent, ResponseUsage,
    SSETextResponseComponent, TextDelta,
};
use crate::llm::text::protocol::anthropic::THINKING_FORMAT;
use crate::llm::text::response::{BufferedEncoder, CallQueue, Finish, Header, Output};

/// The content block that is open in the stream, with the provider's index for it.
#[derive(PartialEq, Eq)]
enum Block {
    Text(Option<u32>),
    Thinking {
        /// Only Anthropic numbers whole blocks. Other providers number fragments.
        index: Option<u32>,
        id: Option<String>,
    },
    Tool(u32),
    Hosted,
}

/// Writes events and keeps track of the open content block.
#[derive(Default)]
struct Writer {
    output: Output,
    header: Header,
    block: Option<Block>,
    index: u32,
}

impl Writer {
    fn send(&mut self, event: &EventOutput<'_>) -> Result<(), EncoderError> {
        self.output.event(Some(event.name()), event)
    }

    fn start(&mut self) -> Result<(), EncoderError> {
        match self.header.start("msg_") {
            Some(metadata) => {
                let event = EventOutput::start(metadata);
                self.output.event(Some(event.name()), &event)
            }
            None => Ok(()),
        }
    }

    /// Returns whether `block` is new. The caller then writes its start event.
    fn enter(&mut self, block: Block) -> Result<bool, EncoderError> {
        let same = match (&self.block, &block) {
            (Some(Block::Text(_)), Block::Text(None)) => true,
            (Some(open), block) => open == block,
            (None, _) => false,
        };
        if !same {
            self.close()?;
            self.start()?;
            self.block = Some(block);
        }
        Ok(!same)
    }

    fn close(&mut self) -> Result<(), EncoderError> {
        if self.block.take().is_some() {
            self.send(&EventOutput::ContentBlockStop { index: self.index })?;
            self.index += 1;
        }
        Ok(())
    }
}

/// Writes Messages events as the components arrive.
///
/// The stop reason and usage wait for the end, because one event reports both.
#[derive(Default)]
pub struct AnthropicSseResponseEncoder {
    writer: Writer,
    calls: CallQueue,
    refused: bool,
    finish: Option<Finish>,
    native_finish: Option<String>,
    usage: Option<ResponseUsage>,
    provider_error: bool,
}

impl AnthropicSseResponseEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn open_text(&mut self, index: Option<u32>) -> Result<(), EncoderError> {
        self.write_calls(true)?;
        if self.writer.enter(Block::Text(index))? {
            let index = self.writer.index;
            self.writer.send(&EventOutput::block_start(index))?;
        }
        Ok(())
    }

    fn text(&mut self, index: Option<u32>, text: &str) -> Result<(), EncoderError> {
        if text.is_empty() {
            return Ok(());
        }
        self.open_text(index)?;
        let index = self.writer.index;
        self.writer.send(&EventOutput::text(index, text))
    }

    fn reasoning<S: AsRef<str>>(
        &mut self,
        detail: &ReasoningDetail<S>,
    ) -> Result<(), EncoderError> {
        // Anthropic can only check signatures and read encrypted reasoning of its own.
        let native = detail
            .format
            .as_ref()
            .is_some_and(|format| format.as_ref() == THINKING_FORMAT);
        let (data, signature) = match &detail.content {
            ReasoningDetailContent::Encrypted { data } if native => (Some(data.as_ref()), None),
            ReasoningDetailContent::Text {
                signature: Some(signature),
                ..
            } if native => (None, Some(signature.as_ref())),
            _ => (None, None),
        };
        let text = detail.text();
        if text.is_none() && data.is_none() && signature.is_none() {
            return Ok(());
        }
        self.write_calls(true)?;
        if data.is_some() {
            self.writer.close()?;
        }
        let block = Block::Thinking {
            index: detail.index.filter(|_| native),
            id: detail.id.as_ref().map(|id| id.as_ref().to_owned()),
        };
        if self.writer.enter(block)? {
            let index = self.writer.index;
            self.writer
                .send(&EventOutput::thinking_start(index, data))?;
        }
        let index = self.writer.index;
        if let Some(text) = text {
            self.writer.send(&EventOutput::thinking(index, text))?;
        }
        if let Some(signature) = signature {
            self.writer
                .send(&EventOutput::signature(index, signature))?;
        }
        if data.is_some() || signature.is_some() {
            self.writer.close()?;
        }
        Ok(())
    }

    fn write_calls(&mut self, flush: bool) -> Result<(), EncoderError> {
        while let Some(part) = self.calls.next_part(flush) {
            if part.started {
                self.writer.enter(Block::Tool(part.call.index))?;
                let index = self.writer.index;
                self.writer.send(&EventOutput::tool_start(
                    index,
                    &part.call.id,
                    &part.call.name,
                ))?;
            }
            // The block starts with an empty input, so an empty object adds nothing.
            if !part.arguments.is_empty() && !(part.ended && part.arguments == "{}") {
                let index = self.writer.index;
                self.writer
                    .send(&EventOutput::arguments(index, part.arguments))?;
            }
            if part.ended {
                self.writer.close()?;
            }
        }
        Ok(())
    }

    fn delta<S: AsRef<str>>(&mut self, delta: &TextDelta<S>) -> Result<(), EncoderError> {
        delta.require_text()?;
        for detail in delta.reasoning()? {
            self.reasoning(&detail)?;
        }
        self.text(delta.content_index, &delta.text()?)?;
        if let Some(citation) = &delta.citation
            && citation.format == CitationFormat::Anthropic
        {
            self.open_text(delta.content_index)?;
            let index = self.writer.index;
            self.writer
                .send(&EventOutput::citation(index, citation.value.borrowed()))?;
        }
        self.refused |= !delta.refusal().is_empty();
        self.text(None, delta.refusal())?;
        if let Some(block) = &delta.hosted_tool_block {
            self.hosted(block.borrowed())?;
        }
        self.calls.push(delta)?;
        self.write_calls(false)
    }

    /// Writes a block of a tool that Anthropic ran. Blocks of other providers have no form here.
    fn hosted(&mut self, content_block: JsonView<&str>) -> Result<(), EncoderError> {
        if !is_hosted_tool_block(content_block) {
            return Ok(());
        }
        self.write_calls(true)?;
        self.writer.close()?;
        self.writer.enter(Block::Hosted)?;
        let index = self.writer.index;
        self.writer.send(&EventOutput::HostedBlockStart {
            index,
            content_block,
        })?;
        self.writer.close()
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
            return self.writer.send(&EventOutput::error(error));
        }
        let metadata = component.metadata();
        if let Some(reason) = &metadata.incomplete {
            self.finish = Some(reason.into());
        }
        if self.writer.header.read(metadata) {
            self.writer.start()?;
        }
        if let Some(usage) = component.usage() {
            let mut usage = usage.borrowed().map_text(str::to_owned);
            if let Some(earlier) = self.usage.take() {
                usage.keep_details(earlier);
            }
            self.usage = Some(usage);
        }
        if matches!(component, SSETextResponseComponent::Completed { .. }) {
            self.finish.get_or_insert(Finish::Stop);
        }
        if let Some(choice) = component.single_choice()? {
            self.delta(&choice.output)?;
            if let Some(finish) = Finish::of(choice) {
                self.finish = Some(finish);
                self.native_finish = choice
                    .native_finish_reason
                    .as_ref()
                    .map(|reason| reason.as_ref().to_owned());
            }
        }
        Ok(())
    }

    fn finalize(&mut self) -> Result<(), EncoderError> {
        if self.provider_error {
            return Ok(());
        }
        let finish = self
            .finish
            .ok_or(EncoderError::IncompleteInput)?
            .with_calls(self.calls.any())
            .with_refusal(self.refused);
        self.writer.start()?;
        self.write_calls(true)?;
        self.writer.close()?;
        let stop = StopReason::encode(finish, self.native_finish.as_deref());
        let usage = self.usage.as_ref().map(Into::into);
        self.writer.send(&EventOutput::delta(Some(stop), usage))?;
        self.writer.send(&EventOutput::MessageStop)
    }
}

impl<S: AsRef<str>> BufferedEncoder<SSETextResponseComponent<S>> for AnthropicSseResponseEncoder {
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

use super::OpenAIResponseSseEvent as Event;
use super::serialize::Wire;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{Content, ResponseMessage, Role};
use crate::llm::text::response::sse::encoder::SseEncoder;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Created,
    ItemAdded,
    PartAdded,
    Delta,
    PartDone,
    ItemDone,
    Completed,
    Error,
}

pub struct OpenAIResponseSseEncoder {
    sse: SseEncoder,
    pending: Option<Tag>,
    sequence: u64,
    response_id: String,
    created: Option<u64>,
    item_id: String,
    items: u32,
    parts: u32,
    refusal: Option<bool>,
    value_done: bool,
    terminal: bool,
    finished: bool,
    failed: bool,
}

impl Default for OpenAIResponseSseEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAIResponseSseEncoder {
    pub fn new() -> Self {
        Self {
            sse: SseEncoder::default(),
            pending: None,
            sequence: 0,
            response_id: String::with_capacity(4096),
            created: None,
            item_id: String::with_capacity(4096),
            items: 0,
            parts: 0,
            refusal: None,
            value_done: false,
            terminal: false,
            finished: false,
            failed: false,
        }
    }

    fn validate<S: AsRef<str>>(&self, event: &Event<'_, S>) -> Result<(), EncoderError> {
        let active = !self.item_id.is_empty();
        let valid = match event {
            Event::Created(metadata) => {
                self.created.is_none()
                    && metadata.created.is_some()
                    && !metadata.id.as_ref().is_empty()
                    && !metadata.model.as_ref().is_empty()
            }
            Event::ItemAdded {
                output_index,
                item_id,
            } => {
                self.created.is_some()
                    && !active
                    && *output_index == self.items
                    && self.items < u32::MAX
                    && !item_id.is_empty()
            }
            Event::PartAdded {
                output_index,
                content_index,
                ..
            } => {
                active
                    && self.refusal.is_none()
                    && *output_index == self.items
                    && *content_index == self.parts
                    && self.parts < u32::MAX
            }
            Event::Delta {
                output_index,
                content_index,
                part,
            }
            | Event::PartDone {
                output_index,
                content_index,
                part,
            } => {
                active
                    && *output_index == self.items
                    && *content_index == self.parts
                    && self.refusal == Some(part.kind())
            }
            Event::ItemDone { output_index, item } => {
                active
                    && self.refusal.is_none()
                    && *output_index == self.items
                    && item
                        .id
                        .as_ref()
                        .is_some_and(|id| id.as_ref() == self.item_id)
                    && Self::part_count(item) == Some(self.parts as usize)
            }
            Event::Completed {
                metadata, output, ..
            } => {
                !active
                    && self.created.is_some()
                    && metadata.created == self.created
                    && metadata.id.as_ref() == self.response_id
                    && !metadata.model.as_ref().is_empty()
                    && output.len() == self.items as usize
                    && output.iter().all(|item| Self::part_count(item).is_some())
            }
            Event::Error(_) => true,
        };
        if valid {
            Ok(())
        } else {
            Err(EncoderError::InvalidInput(
                "invalid Responses SSE lifecycle or output item",
            ))
        }
    }

    fn part_count<S: AsRef<str>>(item: &ResponseMessage<S>) -> Option<usize> {
        let message = &item.message;
        if item.id.as_ref().is_none_or(|id| id.as_ref().is_empty())
            || message.role != Role::Assistant
            || message.tool_calls.is_some()
            || message.tool_call_id.is_some()
            || message.reasoning.is_some()
            || message.reasoning_content.is_some()
            || message.reasoning_details.is_some()
        {
            return None;
        }
        let text_parts = match &message.content {
            None | Some(Content::Null) => 0,
            Some(Content::Text(_) | Content::Object(_)) => 1,
            Some(Content::Array(parts)) => parts.len(),
        };
        if text_parts != 0 && item.refusal.is_some() {
            return None;
        }
        Some(text_parts + usize::from(item.refusal.is_some()))
    }

    fn accept<S: AsRef<str>>(&mut self, event: &Event<'_, S>) {
        match event {
            Event::Created(metadata) => {
                self.response_id.push_str(metadata.id.as_ref());
                self.created = metadata.created;
            }
            Event::ItemAdded { item_id, .. } => self.item_id.push_str(item_id),
            Event::PartAdded { part, .. } => self.refusal = Some(part.kind()),
            Event::PartDone { .. } => {
                self.refusal = None;
                self.parts += 1;
            }
            Event::ItemDone { .. } => {
                self.item_id.clear();
                self.items += 1;
                self.parts = 0;
            }
            Event::Completed { .. } | Event::Error(_) => self.terminal = true,
            Event::Delta { .. } => {}
        }
    }
}

impl<'a, S: AsRef<str>> Encoder<Event<'a, S>> for OpenAIResponseSseEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut Event<'a, S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, Self::Error> {
        if self.failed {
            return Err(EncoderError::InvalidState);
        }
        let Some(event) = component else {
            if self.pending.is_some() {
                return Err(EncoderError::InvalidState);
            }
            if !self.terminal {
                return Err(EncoderError::IncompleteInput);
            }
            self.finished = true;
            return Ok(EncoderStatus::Finished { written: 0 });
        };
        if self.terminal {
            return Err(EncoderError::InvalidState);
        }
        let tag = Self::tag(event);
        if self.pending.is_some_and(|pending| pending != tag) {
            return Err(EncoderError::InvalidState);
        }
        if self.pending.is_none() {
            self.validate(event)?;
        }
        self.pending = Some(tag);
        let mut written = 0;
        loop {
            let next = self
                .sequence
                .checked_add(1)
                .ok_or(EncoderError::LimitExceeded("SSE sequence number"))?;
            let wire = Wire {
                event,
                sequence: self.sequence,
                item_id: &self.item_id,
                value_done: matches!(event, Event::PartDone { .. }) && !self.value_done,
            };
            if !self
                .sse
                .write_event(wire.header(), &wire, output, &mut written)
                .inspect_err(|_| self.failed = true)?
            {
                return Ok(EncoderStatus::NeedOutput { written });
            }
            self.sequence = next;
            if wire.value_done {
                self.value_done = true;
                continue;
            }
            self.value_done = false;
            self.pending = None;
            self.accept(event);
            return Ok(EncoderStatus::ComponentFinished { written });
        }
    }

    fn finish(self) -> Result<(), Self::Error> {
        if self.failed {
            Err(EncoderError::InvalidState)
        } else if !self.finished {
            Err(EncoderError::IncompleteInput)
        } else {
            Ok(())
        }
    }
}

impl OpenAIResponseSseEncoder {
    fn tag<S>(event: &Event<'_, S>) -> Tag {
        match event {
            Event::Created(_) => Tag::Created,
            Event::ItemAdded { .. } => Tag::ItemAdded,
            Event::PartAdded { .. } => Tag::PartAdded,
            Event::Delta { .. } => Tag::Delta,
            Event::PartDone { .. } => Tag::PartDone,
            Event::ItemDone { .. } => Tag::ItemDone,
            Event::Completed { .. } => Tag::Completed,
            Event::Error(_) => Tag::Error,
        }
    }
}

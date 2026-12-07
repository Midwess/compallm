use super::super::serialize::ResponseItemOutput;
use super::OpenAIResponseSseEvent as Event;
use super::OutputPart;
use super::serialize::Wire;
use crate::encoder::{Encoder, EncoderError, EncoderStatus};
use crate::llm::text::component::{Collection, Content, ReasoningDetailContent, ResponseMessage};
use crate::llm::text::response::sse::encoder::SseEncoder;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Created,
    ItemAdded,
    FunctionAdded,
    FunctionDelta,
    FunctionDone,
    ReasoningAdded,
    SummaryAdded,
    SummaryDelta,
    SummaryDone,
    PartAdded,
    Delta,
    PartDone,
    AnnotationAdded,
    ItemDone,
    Completed,
    Incomplete,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Message,
    Function { done: bool },
    Reasoning { summary_open: bool },
}

pub struct OpenAIResponseSseEncoder {
    sse: SseEncoder,
    pending: Option<Tag>,
    sequence: u64,
    response_id: String,
    created: Option<u64>,
    item_id: String,
    item: Option<Item>,
    function_ids: String,
    call_id_len: usize,
    items: u32,
    parts: u32,
    annotations: u32,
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
            item: None,
            function_ids: String::new(),
            call_id_len: 0,
            items: 0,
            parts: 0,
            annotations: 0,
            refusal: None,
            value_done: false,
            terminal: false,
            finished: false,
            failed: false,
        }
    }

    fn validate<S: AsRef<str>>(&self, event: &Event<'_, S>) -> Result<(), EncoderError> {
        let active = self.item.is_some();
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
            }
            | Event::ReasoningAdded {
                output_index,
                item_id,
            } => {
                self.created.is_some()
                    && !active
                    && *output_index == self.items
                    && self.items < u32::MAX
                    && !item_id.is_empty()
            }
            Event::FunctionAdded {
                output_index,
                item_id,
                call_id,
                name,
            } => {
                self.created.is_some()
                    && !active
                    && *output_index == self.items
                    && self.items < u32::MAX
                    && !item_id.is_empty()
                    && !call_id.is_empty()
                    && !name.is_empty()
            }
            Event::FunctionDelta { output_index, .. }
            | Event::FunctionDone { output_index, .. } => {
                self.item == Some(Item::Function { done: false }) && *output_index == self.items
            }
            Event::SummaryAdded {
                output_index,
                summary_index,
            } => {
                self.item
                    == Some(Item::Reasoning {
                        summary_open: false,
                    })
                    && *output_index == self.items
                    && *summary_index == self.parts
                    && self.parts < u32::MAX
            }
            Event::SummaryDelta {
                output_index,
                summary_index,
                ..
            }
            | Event::SummaryDone {
                output_index,
                summary_index,
                ..
            } => {
                self.item == Some(Item::Reasoning { summary_open: true })
                    && *output_index == self.items
                    && *summary_index == self.parts
            }
            Event::PartAdded {
                output_index,
                content_index,
                part,
            } => {
                self.item == Some(Item::Message)
                    && self.refusal.is_none()
                    && *output_index == self.items
                    && *content_index == self.parts
                    && self.parts < u32::MAX
                    && !matches!(
                        part,
                        OutputPart::AnnotatedText { .. } | OutputPart::ScoredText { .. }
                    )
            }
            Event::Delta {
                output_index,
                content_index,
                part,
            } => {
                self.matches_part(*output_index, *content_index, part)
                    && match part {
                        OutputPart::AnnotatedText { .. } => false,
                        OutputPart::ScoredText {
                            annotations,
                            logprobs,
                            ..
                        } => annotations.is_none() && Self::object_count(logprobs).is_some(),
                        _ => true,
                    }
            }
            Event::PartDone {
                output_index,
                content_index,
                part,
            } => {
                self.matches_part(*output_index, *content_index, part)
                    && match part {
                        OutputPart::AnnotatedText { annotations, .. } => {
                            Self::object_count(annotations) == Some(self.annotations as usize)
                        }
                        OutputPart::ScoredText {
                            annotations,
                            logprobs,
                            ..
                        } => {
                            Self::object_count(logprobs).is_some()
                                && annotations.as_ref().map_or(Some(0), Self::object_count)
                                    == Some(self.annotations as usize)
                        }
                        _ => self.annotations == 0,
                    }
            }
            Event::AnnotationAdded {
                output_index,
                content_index,
                annotation_index,
                annotation,
            } => {
                self.item == Some(Item::Message)
                    && *output_index == self.items
                    && *content_index == self.parts
                    && self.refusal == Some(false)
                    && *annotation_index == self.annotations
                    && self.annotations < u32::MAX
                    && annotation.members().is_some()
            }
            Event::ItemDone { output_index, item } => {
                active
                    && self.refusal.is_none()
                    && *output_index == self.items
                    && item
                        .id
                        .as_ref()
                        .is_some_and(|id| id.as_ref() == self.item_id)
                    && self.matches_item(item)
            }
            Event::Completed {
                metadata, output, ..
            }
            | Event::Incomplete {
                metadata, output, ..
            } => {
                !active
                    && metadata.incomplete.is_some() == matches!(event, Event::Incomplete { .. })
                    && self.created.is_some()
                    && metadata.created == self.created
                    && metadata.id.as_ref() == self.response_id
                    && !metadata.model.as_ref().is_empty()
                    && output.len() == self.items as usize
                    && output.iter().all(|item| {
                        (metadata.incomplete.is_some() || !item.incomplete)
                            && ResponseItemOutput::try_from(item).is_ok()
                    })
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

    fn object_count(array: &crate::json::JsonView<&str>) -> Option<usize> {
        let mut entries = array.items()?;
        let mut count = 0;
        entries
            .all(|entry| {
                count += 1;
                entry.as_ref().starts_with('{')
            })
            .then_some(count)
    }

    fn matches_part(&self, output_index: u32, content_index: u32, part: &OutputPart<&str>) -> bool {
        self.item == Some(Item::Message)
            && output_index == self.items
            && content_index == self.parts
            && self.refusal == Some(part.kind())
    }

    fn matches_item<S: AsRef<str>>(&self, item: &ResponseMessage<S>) -> bool {
        let message = &item.message;
        match (self.item, ResponseItemOutput::try_from(item)) {
            (Some(Item::Message), Ok(ResponseItemOutput::Message(_))) => {
                let count = match &message.content {
                    None | Some(Content::Null) => 0,
                    Some(Content::Text(_) | Content::Object(_)) => 1,
                    Some(Content::Array(parts)) => parts.len(),
                    Some(Content::TextBlocksView(_)) => return false,
                };
                count + usize::from(item.refusal.is_some()) == self.parts as usize
            }
            (Some(Item::Function { done: true }), Ok(ResponseItemOutput::Function(_))) => {
                matches!(&message.tool_calls, Some(Collection::Single(call)) if call.id.as_ref() == &self.function_ids[..self.call_id_len]
                    && call.function.name.as_ref() == &self.function_ids[self.call_id_len..])
            }
            (
                Some(Item::Reasoning {
                    summary_open: false,
                }),
                Ok(ResponseItemOutput::Reasoning(_)),
            ) => {
                let count = match &message.reasoning_details {
                    Some(Collection::Single(detail)) => usize::from(matches!(
                        detail.content,
                        ReasoningDetailContent::Summary { .. }
                    )),
                    Some(Collection::Owned(details)) => details
                        .iter()
                        .filter(|detail| {
                            matches!(detail.content, ReasoningDetailContent::Summary { .. })
                        })
                        .count(),
                    _ => 0,
                };
                count == self.parts as usize
            }
            _ => false,
        }
    }

    fn accept<S: AsRef<str>>(&mut self, event: &Event<'_, S>) {
        match event {
            Event::Created(metadata) => {
                self.response_id.push_str(metadata.id.as_ref());
                self.created = metadata.created;
            }
            Event::ItemAdded { item_id, .. } => {
                self.item_id.push_str(item_id);
                self.item = Some(Item::Message);
            }
            Event::FunctionAdded {
                item_id,
                call_id,
                name,
                ..
            } => {
                self.item_id.push_str(item_id);
                self.function_ids.push_str(call_id);
                self.call_id_len = self.function_ids.len();
                self.function_ids.push_str(name);
                self.item = Some(Item::Function { done: false });
            }
            Event::FunctionDone { .. } => self.item = Some(Item::Function { done: true }),
            Event::ReasoningAdded { item_id, .. } => {
                self.item_id.push_str(item_id);
                self.item = Some(Item::Reasoning {
                    summary_open: false,
                });
            }
            Event::SummaryAdded { .. } => self.item = Some(Item::Reasoning { summary_open: true }),
            Event::SummaryDone { .. } => {
                self.item = Some(Item::Reasoning {
                    summary_open: false,
                });
                self.parts += 1;
            }
            Event::PartAdded { part, .. } => self.refusal = Some(part.kind()),
            Event::PartDone { .. } => {
                self.refusal = None;
                self.annotations = 0;
                self.parts += 1;
            }
            Event::AnnotationAdded { .. } => self.annotations += 1,
            Event::ItemDone { .. } => {
                self.item_id.clear();
                self.item = None;
                self.function_ids.clear();
                self.call_id_len = 0;
                self.items += 1;
                self.parts = 0;
            }
            Event::Completed { .. } | Event::Incomplete { .. } | Event::Error(_) => {
                self.terminal = true
            }
            Event::Delta { .. } | Event::FunctionDelta { .. } | Event::SummaryDelta { .. } => {}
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
                function_name: &self.function_ids[self.call_id_len..],
                value_done: matches!(event, Event::PartDone { .. } | Event::SummaryDone { .. })
                    && !self.value_done,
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
            Event::FunctionAdded { .. } => Tag::FunctionAdded,
            Event::FunctionDelta { .. } => Tag::FunctionDelta,
            Event::FunctionDone { .. } => Tag::FunctionDone,
            Event::ReasoningAdded { .. } => Tag::ReasoningAdded,
            Event::SummaryAdded { .. } => Tag::SummaryAdded,
            Event::SummaryDelta { .. } => Tag::SummaryDelta,
            Event::SummaryDone { .. } => Tag::SummaryDone,
            Event::PartAdded { .. } => Tag::PartAdded,
            Event::Delta { .. } => Tag::Delta,
            Event::PartDone { .. } => Tag::PartDone,
            Event::AnnotationAdded { .. } => Tag::AnnotationAdded,
            Event::ItemDone { .. } => Tag::ItemDone,
            Event::Completed { .. } => Tag::Completed,
            Event::Incomplete { .. } => Tag::Incomplete,
            Event::Error(_) => Tag::Error,
        }
    }
}

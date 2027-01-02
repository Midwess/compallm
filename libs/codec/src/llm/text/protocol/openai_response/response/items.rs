use super::sse::{Event, OutputPart, Wire};
use crate::encoder::EncoderError;
use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::{
    CitationFormat, Collection, CompletionTokensDetails, Content, FunctionCall, LongCacheWrites,
    ObjectMessage, PromptTokensDetails, ReasoningDetail, ReasoningDetailContent, ResponseMessage,
    ResponseMetadata, ResponseUsage, ToolCall, ToolType,
};
use crate::llm::text::response::{Call, CallQueue, Citation, Output, unique_id};

/// The format of reasoning that OpenAI summarized or encrypted.
pub(super) const REASONING_FORMAT: &str = "openai-responses-v1";

/// The output item that is still growing.
enum Open {
    /// Holds the provider's index of the text part.
    Text(Option<u32>),
    Refusal,
    /// Holds the provider's index of the open summary part.
    Reasoning(Option<Option<u32>>),
    Call,
}

/// Builds output items. Each item holds one message, tool call, or reasoning block.
#[derive(Default)]
pub(super) struct ItemWriter {
    pub(super) output: Output,
    /// Whether each change is also written as an event.
    streaming: bool,
    sequence: u64,
    items: Vec<ResponseMessage>,
    open: Option<Open>,
    item_id: String,
    function_name: String,
    /// The text of the open part.
    text: String,
    summaries: Vec<ReasoningDetail>,
    annotations: Vec<String>,
    logprobs: Vec<String>,
    /// Character positions of the open text and of the end of all text.
    text_start: usize,
    text_end: usize,
}

impl ItemWriter {
    pub(super) fn streaming() -> Self {
        Self {
            streaming: true,
            ..Self::default()
        }
    }

    pub(super) fn send(&mut self, event: Event<'_>) -> Result<(), EncoderError> {
        if !self.streaming {
            return Ok(());
        }
        // The full value is reported once by itself and once inside its part.
        let steps: &[bool] = match event {
            Event::PartDone { .. } | Event::SummaryDone { .. } => &[true, false],
            _ => &[false],
        };
        for &value_done in steps {
            let wire = Wire {
                event: &event,
                sequence: self.sequence,
                item_id: &self.item_id,
                function_name: &self.function_name,
                value_done,
            };
            self.output.event(Some(wire.name()), &wire)?;
            self.sequence += 1;
        }
        Ok(())
    }

    fn index(&self) -> Result<u32, EncoderError> {
        u32::try_from(self.items.len()).map_err(|_| EncoderError::LimitExceeded("output items"))
    }

    pub(super) fn take_items(&mut self) -> Vec<ResponseMessage> {
        std::mem::take(&mut self.items)
    }

    /// Writes the event that ends the response and repeats all items.
    pub(super) fn end(
        &mut self,
        metadata: &ResponseMetadata,
        usage: Option<&ResponseUsage>,
    ) -> Result<(), EncoderError> {
        let items = self.take_items();
        self.send(Event::Ended {
            metadata,
            output: &items,
            usage,
        })
    }

    /// Keeps an item that already has the Responses form.
    pub(super) fn keep(&mut self, item: ResponseMessage) -> Result<(), EncoderError> {
        self.close(false)?;
        self.items.push(item);
        Ok(())
    }

    /// Marks the last message as cut short.
    pub(super) fn mark_incomplete(&mut self) {
        if let Some(item) = self.items.last_mut()
            && (item.message.content.is_some() || item.refusal.is_some())
        {
            item.incomplete = true;
        }
    }

    pub(super) fn text_end(&self) -> usize {
        self.text_end
    }

    fn open_text(&mut self, part: Option<u32>) -> Result<(), EncoderError> {
        if let Some(Open::Text(open)) = self.open
            && (part.is_none() || part == open)
        {
            return Ok(());
        }
        self.open_message(Open::Text(part), OutputPart::Text(""))
    }

    fn open_message(&mut self, open: Open, part: OutputPart<&str>) -> Result<(), EncoderError> {
        self.close(false)?;
        let output_index = self.index()?;
        self.open = Some(open);
        self.text_start = self.text_end;
        self.item_id = unique_id("msg_");
        self.send(Event::ItemAdded { output_index })?;
        self.send(Event::PartAdded { output_index, part })
    }

    /// Adds text to the message, with the log probabilities of its tokens.
    pub(super) fn add_text(
        &mut self,
        part: Option<u32>,
        text: &str,
        logprobs: Option<JsonView<&str>>,
    ) -> Result<(), EncoderError> {
        if text.is_empty() {
            return Ok(());
        }
        self.open_text(part)?;
        self.text.push_str(text);
        self.text_end += text.chars().count();
        let logprobs = logprobs.filter(|logprobs| logprobs.items().is_some());
        for entry in logprobs.and_then(JsonView::items).into_iter().flatten() {
            self.logprobs.push(entry.as_str().to_owned());
        }
        let part = match logprobs {
            Some(logprobs) => OutputPart::ScoredText {
                text,
                annotations: None,
                logprobs,
            },
            None => OutputPart::Text(text),
        };
        let output_index = self.index()?;
        self.send(Event::Delta { output_index, part })
    }

    pub(super) fn add_refusal(&mut self, text: &str) -> Result<(), EncoderError> {
        if text.is_empty() {
            return Ok(());
        }
        if !matches!(self.open, Some(Open::Refusal)) {
            self.open_message(Open::Refusal, OutputPart::Refusal(""))?;
        }
        self.text.push_str(text);
        let output_index = self.index()?;
        self.send(Event::Delta {
            output_index,
            part: OutputPart::Refusal(text),
        })
    }

    /// Adds an annotation that already has the Responses form.
    pub(super) fn add_annotation(
        &mut self,
        part: Option<u32>,
        annotation: JsonView<&str>,
    ) -> Result<(), EncoderError> {
        self.open_text(part)?;
        let output_index = self.index()?;
        let annotation_index = u32::try_from(self.annotations.len())
            .map_err(|_| EncoderError::LimitExceeded("annotation count"))?;
        self.annotations.push(annotation.as_str().to_owned());
        self.send(Event::AnnotationAdded {
            output_index,
            annotation_index,
            annotation,
        })
    }

    pub(super) fn cite(&mut self, citation: &Citation) -> Result<(), EncoderError> {
        // A citation can arrive after its item ended. Responses has no event for that.
        if !matches!(self.open, Some(Open::Text(_))) || citation.start < self.text_start {
            return Ok(());
        }
        let annotation = citation.responses_annotation(self.text_start)?;
        self.add_annotation(None, JsonView::from_validated(annotation.as_str()))
    }

    pub(super) fn add_reasoning<S: AsRef<str>>(
        &mut self,
        detail: &ReasoningDetail<S>,
    ) -> Result<(), EncoderError> {
        // OpenAI cannot read encrypted reasoning from another provider.
        let native = detail
            .format
            .as_ref()
            .is_some_and(|format| format.as_ref() == REASONING_FORMAT);
        let encrypted = match &detail.content {
            ReasoningDetailContent::Encrypted { data } if native => Some(data.as_ref()),
            _ => None,
        };
        let text = detail.text();
        if text.is_none() && encrypted.is_none() {
            return Ok(());
        }
        let id = detail
            .id
            .as_ref()
            .map(AsRef::as_ref)
            .filter(|id| native && !id.is_empty());
        let same =
            matches!(self.open, Some(Open::Reasoning(_))) && id.is_none_or(|id| id == self.item_id);
        if !same {
            self.close(false)?;
            self.open = Some(Open::Reasoning(None));
            self.item_id = id.map_or_else(|| unique_id("rs_"), str::to_owned);
            let output_index = self.index()?;
            self.send(Event::ReasoningAdded { output_index })?;
        }
        if let Some(text) = text {
            let part = detail.index.filter(|_| native);
            if !matches!(self.open, Some(Open::Reasoning(Some(open))) if open == part) {
                self.close_summary()?;
                self.open = Some(Open::Reasoning(Some(part)));
                let (output_index, summary_index) = (self.index()?, self.summary_index()?);
                self.send(Event::SummaryAdded {
                    output_index,
                    summary_index,
                })?;
            }
            self.text.push_str(text);
            let (output_index, summary_index) = (self.index()?, self.summary_index()?);
            self.send(Event::SummaryDelta {
                output_index,
                summary_index,
                text,
            })?;
        }
        if let Some(data) = encrypted {
            self.close_summary()?;
            self.summaries
                .push(reasoning(ReasoningDetailContent::Encrypted {
                    data: data.to_owned(),
                }));
            self.close(false)?;
        }
        Ok(())
    }

    fn summary_index(&self) -> Result<u32, EncoderError> {
        u32::try_from(self.summaries.len())
            .map_err(|_| EncoderError::LimitExceeded("reasoning summary parts"))
    }

    fn close_summary(&mut self) -> Result<(), EncoderError> {
        if !matches!(self.open, Some(Open::Reasoning(Some(_)))) {
            return Ok(());
        }
        self.open = Some(Open::Reasoning(None));
        let text = std::mem::take(&mut self.text);
        let (output_index, summary_index) = (self.index()?, self.summary_index()?);
        self.send(Event::SummaryDone {
            output_index,
            summary_index,
            text: &text,
        })?;
        self.summaries
            .push(reasoning(ReasoningDetailContent::Summary { summary: text }));
        Ok(())
    }

    /// Writes the parts of `calls` that are ready.
    pub(super) fn add_calls(
        &mut self,
        calls: &mut CallQueue,
        flush: bool,
    ) -> Result<(), EncoderError> {
        while let Some(part) = calls.next_part(flush) {
            if part.started {
                self.start_call(part.call)?;
            }
            let output_index = self.index()?;
            if !part.arguments.is_empty() {
                self.send(Event::FunctionDelta {
                    output_index,
                    arguments: part.arguments,
                })?;
            }
            if part.ended {
                self.end_call(
                    &part.call.id,
                    &part.call.name,
                    JsonArgument::Text(part.call.arguments.clone()),
                )?;
            }
        }
        Ok(())
    }

    fn start_call(&mut self, call: &Call) -> Result<(), EncoderError> {
        self.close(false)?;
        self.open = Some(Open::Call);
        self.item_id = unique_id("fc_");
        self.function_name.clone_from(&call.name);
        let output_index = self.index()?;
        self.send(Event::FunctionAdded {
            output_index,
            call_id: &call.id,
            name: &call.name,
        })
    }

    fn end_call(
        &mut self,
        id: &str,
        name: &str,
        arguments: JsonArgument<String>,
    ) -> Result<(), EncoderError> {
        let output_index = self.index()?;
        self.send(Event::FunctionDone {
            output_index,
            arguments: arguments.as_ref(),
        })?;
        self.open = None;
        let mut item = ResponseMessage::default();
        item.message.tool_calls = Some(Collection::Single(ToolCall {
            id: id.to_owned(),
            kind: ToolType::Function,
            function: FunctionCall {
                name: name.to_owned(),
                arguments,
            },
        }));
        self.finish_item(item)
    }

    /// Adds a call that is already complete.
    pub(super) fn add_whole_call(&mut self, call: ToolCall) -> Result<(), EncoderError> {
        if call.function.name.is_empty() {
            return Err(EncoderError::InvalidInput("tool call without a name"));
        }
        self.close(false)?;
        self.item_id = unique_id("fc_");
        let id = if call.id.is_empty() {
            unique_id("call_")
        } else {
            call.id
        };
        let arguments = if call.function.arguments.as_ref().trim().is_empty() {
            JsonArgument::Text("{}".to_owned())
        } else {
            call.function.arguments
        };
        self.end_call(&id, &call.function.name, arguments)
    }

    /// Ends the open message or reasoning item.
    pub(super) fn close(&mut self, incomplete: bool) -> Result<(), EncoderError> {
        self.close_summary()?;
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        let output_index = self.index()?;
        let text = std::mem::take(&mut self.text);
        let mut item = ResponseMessage::default();
        match open {
            Open::Call => return Err(EncoderError::InvalidState),
            Open::Reasoning(_) => {
                item.message.reasoning_details =
                    Some(Collection::Owned(std::mem::take(&mut self.summaries)));
            }
            Open::Refusal => {
                self.send(Event::PartDone {
                    output_index,
                    part: OutputPart::Refusal(&text),
                })?;
                item.refusal = Some(text);
                item.incomplete = incomplete;
            }
            Open::Text(_) => {
                let annotations = join(&mut self.annotations);
                let logprobs = join(&mut self.logprobs);
                let part = match (&annotations, &logprobs) {
                    (annotations, Some(logprobs)) => OutputPart::ScoredText {
                        text: text.as_str(),
                        annotations: annotations.as_ref().map(JsonView::borrowed),
                        logprobs: logprobs.borrowed(),
                    },
                    (Some(annotations), None) => OutputPart::AnnotatedText {
                        text: text.as_str(),
                        annotations: annotations.borrowed(),
                    },
                    (None, None) => OutputPart::Text(text.as_str()),
                };
                self.send(Event::PartDone { output_index, part })?;
                let format = CitationFormat::OpenAIResponses;
                item.message.content = Some(match (annotations, logprobs) {
                    (citations, Some(logprobs)) => Content::Object(ObjectMessage::ScoredText {
                        text,
                        citations,
                        logprobs,
                        format,
                    }),
                    (Some(citations), None) => Content::Object(ObjectMessage::AnnotatedText {
                        text,
                        citations,
                        format,
                    }),
                    (None, None) => Content::Text(text),
                });
                item.incomplete = incomplete;
            }
        }
        self.finish_item(item)
    }

    fn finish_item(&mut self, mut item: ResponseMessage) -> Result<(), EncoderError> {
        item.id = Some(self.item_id.clone());
        let output_index = self.index()?;
        self.send(Event::ItemDone {
            output_index,
            item: &item,
        })?;
        self.items.push(item);
        Ok(())
    }
}

fn reasoning(content: ReasoningDetailContent) -> ReasoningDetail {
    ReasoningDetail {
        content,
        id: None,
        format: Some(REASONING_FORMAT.to_owned()),
        index: None,
    }
}

fn join(values: &mut Vec<String>) -> Option<JsonView> {
    (!values.is_empty()).then(|| {
        let array = format!("[{}]", values.join(","));
        values.clear();
        JsonView::from_validated(array)
    })
}

/// OpenAI always reports both token details, so clients expect them.
pub(super) fn with_details(usage: ResponseUsage) -> ResponseUsage {
    ResponseUsage {
        prompt_tokens_details: Some(PromptTokensDetails::Cache {
            cached_tokens: usage.cached_tokens(),
            cache_write_tokens: usage.cache_write_tokens(),
            long_writes: LongCacheWrites::default(),
        }),
        completion_tokens_details: Some(CompletionTokensDetails::Reasoning {
            reasoning_tokens: usage.reasoning_tokens().unwrap_or(0),
        }),
        ..usage
    }
}

/// Returns the token array, which Chat Completions puts inside an object.
pub(super) fn token_logprobs<S: AsRef<str>>(logprobs: &JsonView<S>) -> Option<JsonView<&str>> {
    let logprobs = logprobs.borrowed();
    let tokens = match logprobs.items() {
        Some(_) => logprobs,
        None => logprobs.member("content")?,
    };
    tokens.items()?.next().map(|_| tokens)
}

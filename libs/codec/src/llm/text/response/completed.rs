use super::citation::Citation;
use super::finish::Finish;
use crate::encoder::EncoderError;
use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::{
    Collection, CompletionStatus, Content, FunctionCall, Message, ObjectMessage, ReasoningDetail,
    ReasoningDetailContent, ResponseChoice, ResponseError, ResponseMessage, ResponseMetadata,
    ResponseScope, ResponseUsage, Role, SSETextResponseComponent, TextDelta, TextResponseComponent,
    ToolCall, ToolCallDelta, ToolType,
};
use crate::llm::text::protocol::gemini::CALL_SIGNATURE;

pub(in crate::llm::text) type Choice<S = String> = ResponseChoice<ResponseMessage<S>, S>;

/// The values that describe a completed response, apart from its output.
#[derive(Default)]
pub(in crate::llm::text) struct Summary {
    pub metadata: Option<ResponseMetadata>,
    pub usage: Option<ResponseUsage>,
    pub error: Option<ResponseError>,
    /// The normalized and provider reasons, by choice.
    pub finishes: Vec<(u32, Option<String>, Option<String>)>,
}

impl Summary {
    /// Keeps the component, or returns the choice that holds its output.
    ///
    /// A provider can send one reply as several blocks. Each becomes a choice with the same
    /// index. Output of tools that the provider ran itself is left out, because the text
    /// already covers it.
    pub(in crate::llm::text) fn read<S: AsRef<str> + Clone>(
        &mut self,
        component: &TextResponseComponent<S>,
    ) -> Option<Choice> {
        use TextResponseComponent as C;
        let own = |text: S| text.as_ref().to_owned();
        let mut message = ResponseMessage::default();
        match component.clone().map_text(own) {
            C::Choice(choice) => return Some(choice),
            C::TextBlock(text) => message.message.content = Some(Content::Text(text)),
            C::AnnotatedTextBlock {
                text,
                citations,
                format,
            } => {
                message.message.content = Some(Content::Object(ObjectMessage::AnnotatedText {
                    text,
                    citations,
                    format,
                }));
            }
            C::ToolCall(call) => message.message.tool_calls = Some(Collection::Single(call)),
            C::ReasoningBlock(detail) => {
                message.message.reasoning_details = Some(Collection::Single(detail));
            }
            C::HostedToolBlock(_) => return None,
            C::CompletionStatus { scope, status } => {
                let complete =
                    scope == ResponseScope::Response && status == CompletionStatus::Completed;
                if complete && self.finishes.is_empty() {
                    self.finish(0, Some(Finish::Stop.name().to_owned()), None);
                }
                return None;
            }
            C::Metadata(metadata) => {
                if let Some(reason) = &metadata.incomplete {
                    self.finish(0, Some(Finish::from(reason).name().to_owned()), None);
                }
                self.metadata = Some(metadata);
                return None;
            }
            C::StopReason { normalized, native } => {
                self.finish(0, normalized, native);
                return None;
            }
            C::FinishReason {
                scope,
                normalized,
                native,
            } => {
                let index = match scope {
                    ResponseScope::Choice(index) => index,
                    ResponseScope::Response | ResponseScope::OutputItem(_) => 0,
                };
                self.finish(index, normalized, native);
                return None;
            }
            C::IncompleteReason { reason, .. } => {
                self.finish(0, Some(Finish::from(&reason).name().to_owned()), None);
                return None;
            }
            C::Usage(usage) => {
                self.usage = Some(usage);
                return None;
            }
            C::Error(error) => {
                self.error = Some(error);
                return None;
            }
        }
        Some(ResponseChoice {
            index: 0,
            output: message,
            finish_reason: None,
            native_finish_reason: None,
            logprobs: None,
        })
    }

    fn finish(&mut self, index: u32, normalized: Option<String>, native: Option<String>) {
        if normalized.is_some() || native.is_some() {
            self.finishes.push((index, normalized, native));
        }
    }
}

/// A completed response, collected from its components.
///
/// Formats that write a reply as one message need all of its blocks first. The gateway also
/// collects a response when the provider and the client disagree about streaming.
#[derive(Default)]
pub struct CompletedResponse {
    summary: Summary,
    choices: Vec<Choice>,
}

impl CompletedResponse {
    pub fn push<S: AsRef<str> + Clone>(
        &mut self,
        component: &TextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        match self.summary.read(component) {
            Some(choice) => self.add(choice),
            None => Ok(()),
        }
    }

    /// Adds a part of a stream. Its tool calls must be whole, as they are in Gemini streams.
    pub fn push_delta<S: AsRef<str> + Clone>(
        &mut self,
        component: &SSETextResponseComponent<S>,
    ) -> Result<(), EncoderError> {
        let component = component
            .clone()
            .map_text(|text: S| text.as_ref().to_owned());
        let metadata = self.summary.metadata.get_or_insert_default();
        metadata.fill(component.metadata());
        if let Some(reason) = &component.metadata().incomplete {
            metadata.incomplete = Some(reason.clone());
        }
        if let Some(error) = component.error() {
            self.summary.error = Some(error.clone());
        }
        if let Some(usage) = component.usage() {
            self.summary.usage = Some(usage.clone());
        }
        for choice in component.typed_choices()? {
            self.add(Choice {
                index: choice.index,
                output: choice.output.clone().try_into()?,
                finish_reason: choice.finish_reason.clone(),
                native_finish_reason: choice.native_finish_reason.clone(),
                logprobs: None,
            })?;
        }
        for choice in &mut self.choices {
            choice.output.join_text();
        }
        Ok(())
    }

    fn add(&mut self, choice: Choice) -> Result<(), EncoderError> {
        match self
            .choices
            .iter_mut()
            .find(|held| held.index == choice.index)
        {
            Some(held) => {
                held.finish_reason = choice.finish_reason.or(held.finish_reason.take());
                held.native_finish_reason = choice
                    .native_finish_reason
                    .or(held.native_finish_reason.take());
                held.output.append(choice.output)?;
            }
            None => self.choices.push(choice),
        }
        Ok(())
    }

    /// Returns the response, with the finish reason in each choice.
    pub(in crate::llm::text) fn take(&mut self) -> (Summary, Vec<Choice>) {
        let mut summary = std::mem::take(&mut self.summary);
        let mut choices = std::mem::take(&mut self.choices);
        for (index, normalized, native) in summary.finishes.drain(..) {
            let choice = match choices.iter().position(|choice| choice.index == index) {
                Some(position) => &mut choices[position],
                // A reply can end without any output.
                None => choices.push_mut(Choice {
                    index,
                    output: ResponseMessage::default(),
                    finish_reason: None,
                    native_finish_reason: None,
                    logprobs: None,
                }),
            };
            choice.finish_reason = normalized;
            choice.native_finish_reason = native;
        }
        (summary, choices)
    }

    /// Returns the response as the components of a document.
    pub fn into_components(mut self) -> Vec<TextResponseComponent> {
        let (summary, choices) = self.take();
        let choices = choices.into_iter().map(TextResponseComponent::Choice);
        choices
            .chain(summary.metadata.map(TextResponseComponent::Metadata))
            .chain(summary.usage.map(TextResponseComponent::Usage))
            .chain(summary.error.map(TextResponseComponent::Error))
            .collect()
    }

    /// Returns the response as the components of a stream.
    pub fn into_stream(mut self) -> Result<Vec<SSETextResponseComponent>, EncoderError> {
        let (summary, choices) = self.take();
        let metadata = summary.metadata.unwrap_or_default();
        if let Some(error) = summary.error {
            return Ok(vec![SSETextResponseComponent::Error {
                metadata,
                choices: Collection::Owned(Vec::new()),
                usage: None,
                error,
            }]);
        }
        let choices = choices
            .into_iter()
            .map(Choice::into_delta)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(vec![
            SSETextResponseComponent::Delta {
                metadata: metadata.clone(),
                choices: Collection::Owned(choices),
                usage: None,
            },
            SSETextResponseComponent::Completed {
                metadata,
                usage: summary.usage,
            },
        ])
    }
}

impl Choice {
    /// Returns the whole message as one delta.
    pub(in crate::llm::text) fn into_delta(
        mut self,
    ) -> Result<ResponseChoice<TextDelta, String>, EncoderError> {
        if self.output.annotations.is_none()
            && self
                .output
                .gemini_grounding
                .as_ref()
                .is_none_or(|grounding| grounding.grounding_metadata.is_none())
        {
            self.output.annotations =
                Citation::chat_annotations(&self.output.citations())?.map(JsonView::from_validated);
        }
        let output = self.output;
        let calls: Vec<_> = (0..)
            .zip(output.owned_calls()?)
            .map(|(index, call)| ToolCallDelta {
                index,
                id: Some(call.id).filter(|id| !id.is_empty()),
                kind: Some(call.kind),
                arguments: Some(call.function.arguments.as_ref().to_owned()),
                name: Some(call.function.name),
            })
            .collect();
        let message = output.message;
        Ok(ResponseChoice {
            index: self.index,
            output: TextDelta {
                role: Some(Role::Assistant),
                content: message.content,
                audio: output.audio,
                annotations: output.annotations,
                gemini_grounding: output.gemini_grounding,
                refusal: output.refusal,
                tool_calls: (!calls.is_empty()).then_some(Collection::Owned(calls)),
                reasoning: message.reasoning,
                reasoning_content: message.reasoning_content,
                reasoning_details: message.reasoning_details,
                ..Default::default()
            },
            finish_reason: self.finish_reason,
            native_finish_reason: self.native_finish_reason,
            logprobs: self.logprobs,
        })
    }
}

impl TryFrom<TextDelta> for ResponseMessage {
    type Error = EncoderError;

    fn try_from(delta: TextDelta) -> Result<Self, EncoderError> {
        let calls = delta.calls()?;
        let first_call = calls.first().map_or(0, |call| call.index);
        let calls: Vec<_> = calls
            .into_iter()
            .map(|call| ToolCall {
                id: call.id.unwrap_or_default().into_owned(),
                kind: ToolType::Function,
                function: FunctionCall {
                    name: call.name.unwrap_or_default().into_owned(),
                    arguments: JsonArgument::Text(call.arguments.unwrap_or_default().into_owned()),
                },
            })
            .collect();
        let mut message = Self::default();
        message.message.tool_calls = (!calls.is_empty()).then_some(Collection::Owned(calls));
        message.message.reasoning_details = delta.reasoning_details.map(|details| {
            details.map(
                |mut detail| {
                    // A message numbers its calls from zero.
                    if detail.format.as_deref() == Some(CALL_SIGNATURE) {
                        detail.index = detail.index.map(|index| index.saturating_sub(first_call));
                    }
                    detail
                },
                |text| text,
            )
        });
        message.message.content = delta.content;
        message.message.reasoning = delta.reasoning;
        message.message.reasoning_content = delta.reasoning_content;
        message.refusal = delta.refusal;
        message.audio = delta.audio;
        message.annotations = delta.annotations;
        message.gemini_grounding = delta.gemini_grounding;
        Ok(message)
    }
}

impl Default for ResponseMessage {
    fn default() -> Self {
        Self {
            id: None,
            incomplete: false,
            message: Message {
                role: Role::Assistant,
                content: None,
                tool_calls: None,
                tool_call_id: None,
                reasoning: None,
                reasoning_content: None,
                reasoning_details: None,
            },
            refusal: None,
            audio: None,
            annotations: None,
            gemini_grounding: None,
        }
    }
}

impl ResponseMessage {
    /// Adds the next part of the same reply.
    fn append(&mut self, next: Self) -> Result<(), EncoderError> {
        let calls = self.owned_calls()?;
        let first_call = u32::try_from(calls.len())
            .map_err(|_| EncoderError::LimitExceeded("tool call count"))?;
        let mut reasoning = self.owned_reasoning()?;
        for detail in next.owned_reasoning()? {
            match reasoning.last_mut() {
                Some(last) if last.joins(&detail) => last.push_text(&detail),
                _ => reasoning.push(detail),
            }
        }
        reasoning.extend(self.owned_call_signatures());
        reasoning.extend(next.owned_call_signatures().into_iter().map(|mut detail| {
            detail.index = detail.index.map(|index| index + first_call);
            detail
        }));
        let calls: Vec<_> = calls.into_iter().chain(next.owned_calls()?).collect();
        let message = &mut self.message;
        message.tool_calls = (!calls.is_empty()).then_some(Collection::Owned(calls));
        message.reasoning = None;
        message.reasoning_content = None;
        message.reasoning_details = (!reasoning.is_empty()).then_some(Collection::Owned(reasoning));
        message.content = match (message.content.take(), next.message.content) {
            (Some(held), Some(more)) => {
                let mut parts = held.into_parts()?;
                parts.extend(more.into_parts()?);
                Some(Content::Array(parts))
            }
            (held, more) => held.or(more),
        };
        if let Some(refusal) = next.refusal {
            self.refusal.get_or_insert_default().push_str(&refusal);
        }
        // Gemini repeats its grounding, and the last report covers all of the text.
        if let Some(grounding) = next.gemini_grounding
            && grounding.grounding_metadata.is_some()
        {
            self.gemini_grounding = Some(grounding);
        }
        if let Some(grounding) = &mut self.gemini_grounding {
            grounding.text_part_indices.clear();
        }
        self.audio = self.audio.take().or(next.audio);
        self.annotations = self.annotations.take().or(next.annotations);
        Ok(())
    }

    /// Joins text that arrived in pieces.
    fn join_text(&mut self) {
        if let Some(Content::Array(parts)) = &mut self.message.content {
            parts.dedup_by(|next, held| match (held, next) {
                (ObjectMessage::Text { text }, ObjectMessage::Text { text: more }) => {
                    text.push_str(more);
                    true
                }
                _ => false,
            });
        }
    }
}

impl Content {
    fn into_parts(self) -> Result<Vec<ObjectMessage>, EncoderError> {
        Ok(match self {
            Self::Null => Vec::new(),
            Self::Text(text) => vec![ObjectMessage::Text { text }],
            Self::Object(part) => vec![part],
            Self::Array(parts) => parts,
            Self::TextBlocksView(_) => {
                return Err(EncoderError::Unsupported("tool result in a response"));
            }
        })
    }
}

impl ReasoningDetail {
    /// Whether `next` continues the same unsigned text. Signed text is a block of its own.
    pub(in crate::llm::text) fn joins<S: AsRef<str>>(&self, next: &ReasoningDetail<S>) -> bool {
        use ReasoningDetailContent as C;
        self.format.as_deref() == next.format.as_ref().map(AsRef::as_ref)
            && self.format.as_deref() != Some(CALL_SIGNATURE)
            && self.id.as_deref() == next.id.as_ref().map(AsRef::as_ref)
            && matches!(
                (&self.content, &next.content),
                (
                    C::Text {
                        signature: None,
                        ..
                    },
                    C::Text {
                        signature: None,
                        ..
                    }
                ) | (C::Summary { .. }, C::Summary { .. })
            )
    }

    pub(in crate::llm::text) fn push_text<S: AsRef<str>>(&mut self, next: &ReasoningDetail<S>) {
        if let (
            ReasoningDetailContent::Text { text, .. }
            | ReasoningDetailContent::Summary { summary: text },
            Some(more),
        ) = (&mut self.content, next.text())
        {
            text.push_str(more);
        }
    }
}

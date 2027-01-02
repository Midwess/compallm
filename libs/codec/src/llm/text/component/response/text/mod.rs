use super::super::request::{Message, ReasoningDetail, ToolCall};
use super::{
    CitationFormat, CompletionStatus, IncompleteReason, ResponseChoice, ResponseError,
    ResponseMetadata, ResponseScope, ResponseUsage,
};
use crate::json::JsonView;

/// A completed value from a non-streaming text response.
#[derive(Clone, Debug, PartialEq)]
pub enum TextResponseComponent<S = String> {
    Metadata(ResponseMetadata<S>),
    Choice(ResponseChoice<ResponseMessage<S>, S>),
    TextBlock(S),
    AnnotatedTextBlock {
        text: S,
        citations: JsonView<S>,
        format: CitationFormat,
    },
    ToolCall(ToolCall<S>),
    /// A provider-executed tool call or result, never a client function call.
    HostedToolBlock(JsonView<S>),
    ReasoningBlock(ReasoningDetail<S>),
    StopReason {
        normalized: Option<S>,
        native: Option<S>,
    },
    FinishReason {
        scope: ResponseScope,
        normalized: Option<S>,
        native: Option<S>,
    },
    CompletionStatus {
        scope: ResponseScope,
        status: CompletionStatus,
    },
    IncompleteReason {
        scope: ResponseScope,
        reason: IncompleteReason<S>,
    },
    Usage(ResponseUsage<S>),
    Error(ResponseError<S>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseMessage<S = String> {
    pub id: Option<S>,
    pub incomplete: bool,
    pub message: Message<S>,
    pub refusal: Option<S>,
    pub audio: Option<JsonView<S>>,
    pub annotations: Option<JsonView<S>>,
    pub gemini_grounding: Option<Box<GeminiGrounding<S>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeminiGrounding<S = String> {
    pub grounding_metadata: Option<JsonView<S>>,
    pub citation_metadata: Option<JsonView<S>>,
    /// Set only when Gemini blocked the prompt, so the choice has no content.
    pub prompt_feedback: Option<JsonView<S>>,
    pub text_part_indices: Vec<usize>,
}

impl<S> Default for GeminiGrounding<S> {
    fn default() -> Self {
        Self {
            grounding_metadata: None,
            citation_metadata: None,
            prompt_feedback: None,
            text_part_indices: Vec::new(),
        }
    }
}

impl<S> GeminiGrounding<S> {
    /// Most output has no Gemini metadata, so the component holds it only when there is some.
    pub(in crate::llm::text) fn boxed(self) -> Option<Box<Self>> {
        let empty = self.grounding_metadata.is_none()
            && self.citation_metadata.is_none()
            && self.prompt_feedback.is_none()
            && self.text_part_indices.is_empty();
        (!empty).then(|| Box::new(self))
    }

    pub(in crate::llm::text) fn map_text<T>(
        self,
        mut convert: impl FnMut(S) -> T,
    ) -> GeminiGrounding<T> {
        GeminiGrounding {
            grounding_metadata: self
                .grounding_metadata
                .map(|view| view.map_text(&mut convert)),
            citation_metadata: self
                .citation_metadata
                .map(|view| view.map_text(&mut convert)),
            prompt_feedback: self.prompt_feedback.map(|view| view.map_text(convert)),
            text_part_indices: self.text_part_indices,
        }
    }
}

impl<S> ResponseMessage<S> {
    pub(in crate::llm::text) fn prompt_feedback(&self) -> Option<&JsonView<S>> {
        self.gemini_grounding.as_ref()?.prompt_feedback.as_ref()
    }
}

impl<S> TextResponseComponent<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> TextResponseComponent<T> {
        match self {
            Self::Metadata(value) => TextResponseComponent::Metadata(value.map_text(convert)),
            Self::Choice(value) => TextResponseComponent::Choice(value.map_output(
                |value, convert| {
                    ResponseMessage {
                        id: value.id.map(&mut *convert),
                        incomplete: value.incomplete,
                        message: value.message.map_text(&mut *convert),
                        refusal: value.refusal.map(&mut *convert),
                        audio: value.audio.map(|view| view.map_text(&mut *convert)),
                        annotations: value.annotations.map(|view| view.map_text(&mut *convert)),
                        gemini_grounding: value
                            .gemini_grounding
                            .map(|grounding| Box::new(grounding.map_text(convert))),
                    }
                },
                &mut convert,
            )),
            Self::Usage(value) => TextResponseComponent::Usage(value.map_text(convert)),
            Self::TextBlock(value) => TextResponseComponent::TextBlock(convert(value)),
            Self::AnnotatedTextBlock {
                text,
                citations,
                format,
            } => TextResponseComponent::AnnotatedTextBlock {
                text: convert(text),
                citations: citations.map_text(convert),
                format,
            },
            Self::HostedToolBlock(value) => {
                TextResponseComponent::HostedToolBlock(value.map_text(convert))
            }
            Self::ToolCall(value) => TextResponseComponent::ToolCall(value.map_text(convert)),
            Self::ReasoningBlock(value) => {
                TextResponseComponent::ReasoningBlock(value.map_text(convert))
            }
            Self::StopReason { normalized, native } => TextResponseComponent::StopReason {
                normalized: normalized.map(&mut convert),
                native: native.map(convert),
            },
            Self::FinishReason {
                scope,
                normalized,
                native,
            } => TextResponseComponent::FinishReason {
                scope,
                normalized: normalized.map(&mut convert),
                native: native.map(convert),
            },
            Self::CompletionStatus { scope, status } => {
                TextResponseComponent::CompletionStatus { scope, status }
            }
            Self::IncompleteReason { scope, reason } => TextResponseComponent::IncompleteReason {
                scope,
                reason: reason.map_text(convert),
            },
            Self::Error(value) => TextResponseComponent::Error(value.map_text(convert)),
        }
    }
}

impl<S: Into<String>> TextResponseComponent<S> {
    pub fn into_owned(self) -> TextResponseComponent {
        self.map_text(Into::into)
    }
}

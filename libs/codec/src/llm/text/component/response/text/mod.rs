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
}

impl<S> TextResponseComponent<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> TextResponseComponent<T> {
        match self {
            Self::Metadata(value) => TextResponseComponent::Metadata(value.map_text(convert)),
            Self::Choice(value) => TextResponseComponent::Choice(value.map_output(
                |value, convert| ResponseMessage {
                    id: value.id.map(&mut *convert),
                    incomplete: value.incomplete,
                    message: value.message.map_text(&mut *convert),
                    refusal: value.refusal.map(convert),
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

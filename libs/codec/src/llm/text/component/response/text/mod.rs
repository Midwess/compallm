use super::super::request::Message;
use super::{ResponseChoice, ResponseError, ResponseMetadata, ResponseUsage};

/// A completed value from a non-streaming text response.
#[derive(Clone, Debug, PartialEq)]
pub enum TextResponseComponent<S = String> {
    Metadata(ResponseMetadata<S>),
    Choice(ResponseChoice<ResponseMessage<S>, S>),
    TextBlock(S),
    StopReason {
        normalized: Option<S>,
        native: Option<S>,
    },
    Usage(ResponseUsage<S>),
    Error(ResponseError<S>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseMessage<S = String> {
    pub id: Option<S>,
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
                    message: value.message.map_text(&mut *convert),
                    refusal: value.refusal.map(convert),
                },
                &mut convert,
            )),
            Self::Usage(value) => TextResponseComponent::Usage(value.map_text(convert)),
            Self::TextBlock(value) => TextResponseComponent::TextBlock(convert(value)),
            Self::StopReason { normalized, native } => TextResponseComponent::StopReason {
                normalized: normalized.map(&mut convert),
                native: native.map(convert),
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

use super::{Collection, ToolType};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message<S = String> {
    pub role: Role,
    pub content: Option<Content<S>>,
    pub tool_calls: Option<Collection<ToolCall<S>, S>>,
    pub tool_call_id: Option<S>,
    pub reasoning: Option<S>,
    pub reasoning_content: Option<S>,
    pub reasoning_details: Option<Collection<ReasoningDetail<S>, S>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content<S = String> {
    Null,
    Text(S),
    Object(ObjectMessage<S>),
    Array(Vec<ObjectMessage<S>>),
    /// A validated array of wire text blocks, retained as JSON without collecting the blocks.
    TextBlocksView(crate::json::JsonView<S>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectMessage<S = String> {
    Image {
        source: ImageSource<S>,
    },
    /// A document, such as a PDF, supplied as model input.
    File {
        source: FileSource<S>,
        name: Option<S>,
    },
    /// Base64 audio supplied as model input; the format is a short name such as `wav`.
    Audio {
        format: S,
        data: S,
    },
    Text {
        text: S,
    },
    AnnotatedText {
        text: S,
        citations: crate::json::JsonView<S>,
        format: super::super::response::CitationFormat,
    },
    ScoredText {
        text: S,
        citations: Option<crate::json::JsonView<S>>,
        logprobs: crate::json::JsonView<S>,
        format: super::super::response::CitationFormat,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageSource<S = String> {
    Url(S),
    Inline { mime_type: Option<S>, data: S },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileSource<S = String> {
    Url(S),
    Inline {
        mime_type: S,
        data: S,
    },
    /// An identifier issued by the provider that stores the file.
    Id(S),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall<S = String> {
    pub id: S,
    pub kind: ToolType,
    pub function: FunctionCall<S>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionCall<S = String> {
    pub name: S,
    pub arguments: crate::json::JsonArgument<S>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasoningDetail<S = String> {
    pub content: ReasoningDetailContent<S>,
    pub id: Option<S>,
    pub format: Option<S>,
    pub index: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReasoningDetailContent<S = String> {
    Summary { summary: S },
    Text { text: S, signature: Option<S> },
    Encrypted { data: S },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    System,
    Developer,
    User,
    Assistant,
    Tool,
}

impl<S> Message<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> Message<T> {
        Message {
            role: self.role,
            content: self.content.map(|value| value.map_text(&mut convert)),
            tool_calls: self.tool_calls.map(|calls| match calls {
                Collection::Single(call) => Collection::Single(call.map_text(&mut convert)),
                Collection::View(view) => Collection::View(view.map_text(&mut convert)),

                Collection::Owned(calls) => Collection::Owned(
                    calls
                        .into_iter()
                        .map(|call| call.map_text(&mut convert))
                        .collect(),
                ),
            }),
            tool_call_id: self.tool_call_id.map(&mut convert),
            reasoning: self.reasoning.map(&mut convert),
            reasoning_content: self.reasoning_content.map(&mut convert),
            reasoning_details: self.reasoning_details.map(|details| match details {
                Collection::Single(detail) => Collection::Single(detail.map_text(&mut convert)),
                Collection::View(view) => Collection::View(view.map_text(&mut convert)),

                Collection::Owned(details) => Collection::Owned(
                    details
                        .into_iter()
                        .map(|detail| detail.map_text(&mut convert))
                        .collect(),
                ),
            }),
        }
    }
}

impl<S> Content<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> Content<T> {
        match self {
            Self::Null => Content::Null,
            Self::Text(text) => Content::Text(convert(text)),
            Self::Object(value) => Content::Object(value.map_text(&mut convert)),
            Self::TextBlocksView(view) => Content::TextBlocksView(view.map_text(convert)),
            Self::Array(parts) => Content::Array(
                parts
                    .into_iter()
                    .map(|part| part.map_text(&mut convert))
                    .collect(),
            ),
        }
    }
}

impl<S> ObjectMessage<S> {
    pub(crate) fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> ObjectMessage<T> {
        match self {
            Self::Image { source } => ObjectMessage::Image {
                source: match source {
                    ImageSource::Url(url) => ImageSource::Url(convert(url)),
                    ImageSource::Inline { mime_type, data } => ImageSource::Inline {
                        mime_type: mime_type.map(&mut convert),
                        data: convert(data),
                    },
                },
            },
            Self::File { source, name } => ObjectMessage::File {
                source: match source {
                    FileSource::Url(url) => FileSource::Url(convert(url)),
                    FileSource::Inline { mime_type, data } => FileSource::Inline {
                        mime_type: convert(mime_type),
                        data: convert(data),
                    },
                    FileSource::Id(id) => FileSource::Id(convert(id)),
                },
                name: name.map(convert),
            },
            Self::Audio { format, data } => ObjectMessage::Audio {
                format: convert(format),
                data: convert(data),
            },
            Self::Text { text } => ObjectMessage::Text {
                text: convert(text),
            },
            Self::AnnotatedText {
                text,
                citations,
                format,
            } => ObjectMessage::AnnotatedText {
                text: convert(text),
                citations: citations.map_text(convert),
                format,
            },
            Self::ScoredText {
                text,
                citations,
                logprobs,
                format,
            } => ObjectMessage::ScoredText {
                text: convert(text),
                citations: citations.map(|value| value.map_text(&mut convert)),
                logprobs: logprobs.map_text(convert),
                format,
            },
        }
    }
}

impl<S> ToolCall<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> ToolCall<T> {
        ToolCall {
            id: convert(self.id),
            kind: self.kind,
            function: FunctionCall {
                name: convert(self.function.name),
                arguments: self.function.arguments.map_text(convert),
            },
        }
    }
}
impl<S: AsRef<str>> ReasoningDetail<S> {
    pub(in crate::llm::text) fn borrowed(&self) -> ReasoningDetail<&str> {
        ReasoningDetail {
            content: match &self.content {
                ReasoningDetailContent::Summary { summary } => ReasoningDetailContent::Summary {
                    summary: summary.as_ref(),
                },
                ReasoningDetailContent::Text { text, signature } => ReasoningDetailContent::Text {
                    text: text.as_ref(),
                    signature: signature.as_ref().map(AsRef::as_ref),
                },
                ReasoningDetailContent::Encrypted { data } => ReasoningDetailContent::Encrypted {
                    data: data.as_ref(),
                },
            },
            id: self.id.as_ref().map(AsRef::as_ref),
            format: self.format.as_ref().map(AsRef::as_ref),
            index: self.index,
        }
    }
}

impl<S> ReasoningDetail<S> {
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> ReasoningDetail<T> {
        let content = match self.content {
            ReasoningDetailContent::Summary { summary } => ReasoningDetailContent::Summary {
                summary: convert(summary),
            },
            ReasoningDetailContent::Text { text, signature } => ReasoningDetailContent::Text {
                text: convert(text),
                signature: signature.map(&mut convert),
            },
            ReasoningDetailContent::Encrypted { data } => ReasoningDetailContent::Encrypted {
                data: convert(data),
            },
        };
        ReasoningDetail {
            content,
            id: self.id.map(&mut convert),
            format: self.format.map(&mut convert),
            index: self.index,
        }
    }
}

use super::super::request::{Collection, Content, ReasoningDetail, Role, ToolType};
use super::{
    CitationFormat, GeminiGrounding, ResponseChoice, ResponseError, ResponseMetadata, ResponseUsage,
};
use crate::json::JsonView;

pub type StreamChoices<S> = Collection<ResponseChoice<TextDelta<S>, S>, S>;

/// A decoded response event, not an assembled message or a transport boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum SSETextResponseComponent<S = String> {
    Metadata(ResponseMetadata<S>),
    Delta {
        metadata: ResponseMetadata<S>,
        choices: StreamChoices<S>,
        usage: Option<ResponseUsage<S>>,
    },
    Usage {
        metadata: ResponseMetadata<S>,
        usage: ResponseUsage<S>,
    },
    Completed {
        metadata: ResponseMetadata<S>,
        usage: Option<ResponseUsage<S>>,
    },
    Error {
        metadata: ResponseMetadata<S>,
        choices: StreamChoices<S>,
        usage: Option<ResponseUsage<S>>,
        error: ResponseError<S>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextDelta<S = String> {
    pub role: Option<Role>,
    pub content: Option<Content<S>>,
    pub content_index: Option<u32>,
    pub citation: Option<CitationDelta<S>>,
    pub audio: Option<JsonView<S>>,
    pub hosted_tool_block: Option<JsonView<S>>,
    pub annotations: Option<JsonView<S>>,
    /// Gemini candidate metadata, which can arrive on a delta without content.
    pub gemini_grounding: Option<Box<GeminiGrounding<S>>>,
    pub refusal: Option<S>,
    pub tool_calls: Option<Collection<ToolCallDelta<S>, S>>,
    pub reasoning: Option<S>,
    pub reasoning_content: Option<S>,
    pub reasoning_details: Option<Collection<ReasoningDetail<S>, S>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CitationDelta<S = String> {
    pub format: CitationFormat,
    pub index: Option<u32>,
    pub value: JsonView<S>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallDelta<S = String> {
    pub index: u32,
    pub id: Option<S>,
    pub kind: Option<ToolType>,
    pub name: Option<S>,
    pub arguments: Option<S>,
}

impl<S> SSETextResponseComponent<S> {
    #[inline]
    pub(in crate::llm::text) fn from_chunk(
        metadata: ResponseMetadata<S>,
        choices: StreamChoices<S>,
        usage: Option<ResponseUsage<S>>,
        error: Option<ResponseError<S>>,
    ) -> Self
    where
        S: AsRef<str>,
    {
        if let Some(error) = error {
            Self::Error {
                metadata,
                choices,
                usage,
                error,
            }
        } else if choices.is_empty() {
            match usage {
                Some(usage) => Self::Usage { metadata, usage },
                None => Self::Metadata(metadata),
            }
        } else {
            Self::Delta {
                metadata,
                choices,
                usage,
            }
        }
    }

    pub fn metadata(&self) -> &ResponseMetadata<S> {
        match self {
            Self::Metadata(metadata)
            | Self::Delta { metadata, .. }
            | Self::Usage { metadata, .. }
            | Self::Completed { metadata, .. }
            | Self::Error { metadata, .. } => metadata,
        }
    }

    pub fn choices(&self) -> Option<&StreamChoices<S>> {
        match self {
            Self::Delta { choices, .. } | Self::Error { choices, .. } => Some(choices),
            _ => None,
        }
    }

    pub fn usage(&self) -> Option<&ResponseUsage<S>> {
        match self {
            Self::Usage { usage, .. } => Some(usage),
            Self::Delta { usage, .. }
            | Self::Completed { usage, .. }
            | Self::Error { usage, .. } => usage.as_ref(),
            Self::Metadata(_) => None,
        }
    }

    pub fn error(&self) -> Option<&ResponseError<S>> {
        match self {
            Self::Error { error, .. } => Some(error),
            _ => None,
        }
    }

    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> SSETextResponseComponent<T> {
        use SSETextResponseComponent as E;
        let choices_map = |choices: StreamChoices<S>, convert: &mut _| {
            choices.map_with_text(
                |choice, convert| choice.map_output(TextDelta::map_text, convert),
                convert,
            )
        };
        match self {
            Self::Metadata(metadata) => E::Metadata(metadata.map_text(convert)),
            Self::Delta {
                metadata,
                choices,
                usage,
            } => E::Delta {
                metadata: metadata.map_text(&mut convert),
                choices: choices_map(choices, &mut convert),
                usage: usage.map(|value| value.map_text(convert)),
            },
            Self::Usage { metadata, usage } => E::Usage {
                metadata: metadata.map_text(&mut convert),
                usage: usage.map_text(convert),
            },
            Self::Completed { metadata, usage } => E::Completed {
                metadata: metadata.map_text(&mut convert),
                usage: usage.map(|value| value.map_text(convert)),
            },
            Self::Error {
                metadata,
                choices,
                usage,
                error,
            } => E::Error {
                metadata: metadata.map_text(&mut convert),
                choices: choices_map(choices, &mut convert),
                usage: usage.map(|value| value.map_text(&mut convert)),
                error: error.map_text(convert),
            },
        }
    }
}

impl<S: Into<String>> SSETextResponseComponent<S> {
    pub fn into_owned(self) -> SSETextResponseComponent {
        self.map_text(Into::into)
    }
}

impl<S> TextDelta<S> {
    pub(in crate::llm::text) fn map_text<T, F: FnMut(S) -> T>(
        self,
        convert: &mut F,
    ) -> TextDelta<T> {
        TextDelta {
            role: self.role,
            content: self.content.map(|value| value.map_text(&mut *convert)),
            content_index: self.content_index,
            citation: self.citation.map(|citation| CitationDelta {
                format: citation.format,
                index: citation.index,
                value: citation.value.map_text(&mut *convert),
            }),
            hosted_tool_block: self
                .hosted_tool_block
                .map(|view| view.map_text(&mut *convert)),
            audio: self.audio.map(|view| view.map_text(&mut *convert)),
            annotations: self.annotations.map(|view| view.map_text(&mut *convert)),
            gemini_grounding: self
                .gemini_grounding
                .map(|grounding| Box::new(grounding.map_text(&mut *convert))),
            refusal: self.refusal.map(&mut *convert),
            tool_calls: self.tool_calls.map(|values| {
                values.map_with_text(|value, convert| value.map_text(convert), &mut *convert)
            }),
            reasoning: self.reasoning.map(&mut *convert),
            reasoning_content: self.reasoning_content.map(&mut *convert),
            reasoning_details: self.reasoning_details.map(|values| {
                values.map_with_text(|value, convert| value.map_text(convert), convert)
            }),
        }
    }
}

impl<S> ToolCallDelta<S> {
    pub(in crate::llm::text) fn map_text<T>(
        self,
        mut convert: impl FnMut(S) -> T,
    ) -> ToolCallDelta<T> {
        ToolCallDelta {
            index: self.index,
            id: self.id.map(&mut convert),
            kind: self.kind,
            name: self.name.map(&mut convert),
            arguments: self.arguments.map(convert),
        }
    }
}

use super::super::request::{Collection, Content, ReasoningDetail, Role, ToolType};
use super::{ResponseChoice, ResponseError, ResponseMetadata, ResponseUsage};

/// One decoded Chat Completions chunk, not an assembled message or an SSE boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct SSETextResponseComponent<S = String> {
    pub metadata: ResponseMetadata<S>,
    pub choices: Collection<ResponseChoice<TextDelta<S>, S>, S>,
    pub usage: Option<ResponseUsage<S>>,
    pub error: Option<ResponseError<S>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextDelta<S = String> {
    pub role: Option<Role>,
    pub content: Option<Content<S>>,
    pub refusal: Option<S>,
    pub tool_calls: Option<Collection<ToolCallDelta<S>, S>>,
    pub reasoning: Option<S>,
    pub reasoning_content: Option<S>,
    pub reasoning_details: Option<Collection<ReasoningDetail<S>, S>>,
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
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> SSETextResponseComponent<T> {
        SSETextResponseComponent {
            metadata: self.metadata.map_text(&mut convert),
            choices: self.choices.map_with_text(
                |choice, convert| choice.map_output(TextDelta::map_text, convert),
                &mut convert,
            ),
            usage: self.usage.map(|value| value.map_text(&mut convert)),
            error: self.error.map(|value| value.map_text(convert)),
        }
    }
}

impl<S: Into<String>> SSETextResponseComponent<S> {
    pub fn into_owned(self) -> SSETextResponseComponent {
        self.map_text(Into::into)
    }
}

impl<S> TextDelta<S> {
    fn map_text<T, F: FnMut(S) -> T>(self, convert: &mut F) -> TextDelta<T> {
        TextDelta {
            role: self.role,
            content: self.content.map(|value| value.map_text(&mut *convert)),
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
    fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> ToolCallDelta<T> {
        ToolCallDelta {
            index: self.index,
            id: self.id.map(&mut convert),
            kind: self.kind,
            name: self.name.map(&mut convert),
            arguments: self.arguments.map(convert),
        }
    }
}

//! Reads response fields that providers fill in different ways.

use crate::encoder::EncoderError;
use crate::json::{JsonArgument, JsonView};
use crate::llm::text::component::{
    Collection, Content, FunctionCall, ObjectMessage, ReasoningDetail, ReasoningDetailContent,
    ResponseChoice, ResponseMessage, SSETextResponseComponent, TextDelta, ToolCall, ToolCallDelta,
    ToolType,
};
use crate::llm::text::protocol::gemini::CALL_SIGNATURE;
use serde::Deserialize;
use smallvec::SmallVec;
use std::borrow::Cow;

#[derive(Deserialize)]
struct CallInput<'a> {
    index: Option<u32>,
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    function: Option<FunctionInput<'a>>,
}

#[derive(Default, Deserialize)]
struct FunctionInput<'a> {
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    arguments: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct ReasoningInput<'a> {
    #[serde(borrow)]
    text: Option<Cow<'a, str>>,
    #[serde(borrow)]
    summary: Option<Cow<'a, str>>,
    #[serde(borrow)]
    data: Option<Cow<'a, str>>,
    #[serde(borrow)]
    signature: Option<Cow<'a, str>>,
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    format: Option<Cow<'a, str>>,
    index: Option<u32>,
}

impl<'a> ReasoningInput<'a> {
    fn detail(self) -> Option<ReasoningDetail<Cow<'a, str>>> {
        let content = match self {
            Self {
                data: Some(data), ..
            } => ReasoningDetailContent::Encrypted { data },
            Self {
                summary: Some(summary),
                ..
            } => ReasoningDetailContent::Summary { summary },
            Self {
                text: None,
                signature: None,
                ..
            } => return None,
            Self {
                text, signature, ..
            } => ReasoningDetailContent::Text {
                text: text.unwrap_or_default(),
                signature,
            },
        };
        Some(ReasoningDetail {
            content,
            id: self.id,
            format: self.format,
            index: self.index,
        })
    }
}

/// A list that holds the usual single value of a stream delta without an allocation.
pub(in crate::llm::text) type Few<T> = SmallVec<[T; 1]>;

fn read_items<'a, T: Deserialize<'a>>(view: JsonView<&'a str>) -> Result<Few<T>, EncoderError> {
    view.items()
        .ok_or(EncoderError::InvalidInput("expected an array"))?
        .map(|item| {
            serde_json::from_str(item.as_str())
                .map_err(|_| EncoderError::InvalidInput("unreadable response array item"))
        })
        .collect()
}

fn typed<T, S>(values: &Collection<T, S>) -> &[T] {
    match values {
        Collection::Single(value) => std::slice::from_ref(value),
        Collection::Owned(values) => values,
        Collection::View(_) => &[],
    }
}

fn read_reasoning<'a, S: AsRef<str>>(
    reasoning: Option<&'a S>,
    reasoning_content: Option<&'a S>,
    details: Option<&'a Collection<ReasoningDetail<S>, S>>,
) -> Result<Few<ReasoningDetail<Cow<'a, str>>>, EncoderError> {
    let mut read: Few<_> = match details {
        None => Few::new(),
        Some(Collection::View(view)) => read_items::<ReasoningInput<'_>>(view.borrowed())?
            .into_iter()
            .filter_map(ReasoningInput::detail)
            .collect(),
        Some(details) => typed(details)
            .iter()
            .map(|detail| detail.borrowed().map_text(Cow::Borrowed))
            .collect(),
    };
    read.retain(|detail| {
        detail.format.as_deref() != Some(CALL_SIGNATURE)
            && match &detail.content {
                ReasoningDetailContent::Text { text, signature } => {
                    !text.is_empty() || signature.is_some()
                }
                ReasoningDetailContent::Summary { summary } => !summary.is_empty(),
                ReasoningDetailContent::Encrypted { .. } => true,
            }
    });
    // Providers repeat the same text in these fields.
    if read.iter().all(|detail| detail.content.is_encrypted())
        && let Some(text) = reasoning_content.or(reasoning).map(AsRef::as_ref)
        && !text.is_empty()
    {
        read.push(ReasoningDetail {
            content: ReasoningDetailContent::Text {
                text: Cow::Borrowed(text),
                signature: None,
            },
            id: None,
            format: None,
            index: None,
        });
    }
    Ok(read)
}

impl<S> ReasoningDetailContent<S> {
    pub(in crate::llm::text) fn is_encrypted(&self) -> bool {
        matches!(self, Self::Encrypted { .. })
    }
}

/// Appends text, and keeps a single piece borrowed.
fn append_text<'a>(joined: &mut Cow<'a, str>, text: Cow<'a, str>) {
    if joined.is_empty() {
        *joined = text;
    } else if !text.is_empty() {
        joined.to_mut().push_str(&text);
    }
}

/// Returns the readable text of all details.
pub(in crate::llm::text) fn reasoning_text<'a>(
    details: Few<ReasoningDetail<Cow<'a, str>>>,
) -> Cow<'a, str> {
    let mut joined = Cow::Borrowed("");
    for detail in details {
        match detail.content {
            ReasoningDetailContent::Text { text, .. }
            | ReasoningDetailContent::Summary { summary: text } => append_text(&mut joined, text),
            ReasoningDetailContent::Encrypted { .. } => {}
        }
    }
    joined
}

impl<S: AsRef<str>> ReasoningDetail<S> {
    /// Returns the readable text, which encrypted reasoning does not have.
    pub(in crate::llm::text) fn text(&self) -> Option<&str> {
        match &self.content {
            ReasoningDetailContent::Text { text, .. }
            | ReasoningDetailContent::Summary { summary: text } => {
                Some(text.as_ref()).filter(|text| !text.is_empty())
            }
            ReasoningDetailContent::Encrypted { .. } => None,
        }
    }
}

impl<S: AsRef<str>> Content<S> {
    /// Returns the text of all parts.
    pub(in crate::llm::text) fn joined_text(&self) -> Result<Cow<'_, str>, EncoderError> {
        let parts = match self {
            Self::Null => return Ok(Cow::Borrowed("")),
            Self::Text(text) => return Ok(Cow::Borrowed(text.as_ref())),
            Self::Object(part) => return part.output_text().map(Cow::Borrowed),
            Self::Array(parts) => parts,
            Self::TextBlocksView(_) => {
                return Err(EncoderError::Unsupported("tool result in a response"));
            }
        };
        let mut joined = Cow::Borrowed("");
        for part in parts {
            append_text(&mut joined, Cow::Borrowed(part.output_text()?));
        }
        Ok(joined)
    }
}

impl<S: AsRef<str>> ObjectMessage<S> {
    pub(in crate::llm::text) fn output_text(&self) -> Result<&str, EncoderError> {
        match self {
            Self::Text { text }
            | Self::AnnotatedText { text, .. }
            | Self::ScoredText { text, .. } => Ok(text.as_ref()),
            _ => Err(EncoderError::Unsupported("image, file, or audio output")),
        }
    }
}

fn borrow<S: AsRef<str>>(value: &S) -> &str {
    value.as_ref()
}

fn borrow_collection<'a, T, U, S: AsRef<str>>(
    values: &'a Collection<T, S>,
    mut borrow: impl FnMut(&'a T) -> U,
) -> Collection<U, &'a str> {
    match values {
        Collection::Single(value) => Collection::Single(borrow(value)),
        Collection::Owned(values) => match values.as_slice() {
            [value] => Collection::Single(borrow(value)),
            values => Collection::Owned(values.iter().map(borrow).collect()),
        },
        Collection::View(view) => Collection::View(view.borrowed()),
    }
}

impl<S: AsRef<str>> ToolCallDelta<S> {
    fn borrowed(&self) -> ToolCallDelta<&str> {
        ToolCallDelta {
            index: self.index,
            id: self.id.as_ref().map(borrow),
            kind: self.kind,
            name: self.name.as_ref().map(borrow),
            arguments: self.arguments.as_ref().map(borrow),
        }
    }
}

impl<S> SSETextResponseComponent<S> {
    pub(in crate::llm::text) fn typed_choices(
        &self,
    ) -> Result<&[ResponseChoice<TextDelta<S>, S>], EncoderError> {
        match self.choices() {
            None => Ok(&[]),
            Some(Collection::View(_)) => Err(EncoderError::Unsupported("untyped response choices")),
            Some(choices) => Ok(typed(choices)),
        }
    }

    /// Returns the choice for formats that have only one reply.
    pub(in crate::llm::text) fn single_choice(
        &self,
    ) -> Result<Option<&ResponseChoice<TextDelta<S>, S>>, EncoderError> {
        match self.typed_choices()? {
            [] => Ok(None),
            [choice] if choice.index == 0 => Ok(Some(choice)),
            _ => Err(EncoderError::Unsupported("several response choices")),
        }
    }
}

impl<S: AsRef<str>> TextDelta<S> {
    /// Borrows the fields that Chat Completions has. Citations and hosted tool blocks are
    /// left out, because Chat writes them differently or not at all.
    pub(in crate::llm::text) fn chat_fields<'a>(&'a self, text: &'a str) -> TextDelta<&'a str> {
        TextDelta {
            role: self.role,
            content: self.content.as_ref().map(|content| match content {
                Content::Null => Content::Null,
                _ => Content::Text(text),
            }),
            audio: self.audio.as_ref().map(JsonView::borrowed),
            annotations: self.annotations.as_ref().map(JsonView::borrowed),
            refusal: self.refusal.as_ref().map(borrow),
            tool_calls: self
                .tool_calls
                .as_ref()
                .map(|calls| borrow_collection(calls, ToolCallDelta::borrowed)),
            reasoning: self.reasoning.as_ref().map(borrow),
            reasoning_content: self.reasoning_content.as_ref().map(borrow),
            reasoning_details: self
                .reasoning_details
                .as_ref()
                .map(|details| borrow_collection(details, ReasoningDetail::borrowed)),
            ..Default::default()
        }
    }

    pub(in crate::llm::text) fn text(&self) -> Result<Cow<'_, str>, EncoderError> {
        self.content
            .as_ref()
            .map_or(Ok(Cow::Borrowed("")), Content::joined_text)
    }

    pub(in crate::llm::text) fn refusal(&self) -> &str {
        self.refusal.as_ref().map_or("", AsRef::as_ref)
    }

    /// Returns the reasoning once, whichever fields the provider used.
    pub(in crate::llm::text) fn reasoning(
        &self,
    ) -> Result<Few<ReasoningDetail<Cow<'_, str>>>, EncoderError> {
        read_reasoning(
            self.reasoning.as_ref(),
            self.reasoning_content.as_ref(),
            self.reasoning_details.as_ref(),
        )
    }

    pub(in crate::llm::text) fn calls(
        &self,
    ) -> Result<Few<ToolCallDelta<Cow<'_, str>>>, EncoderError> {
        Ok(match &self.tool_calls {
            None => Few::new(),
            Some(Collection::View(view)) => (0..)
                .zip(read_items::<CallInput<'_>>(view.borrowed())?)
                .map(|(position, call)| {
                    let function = call.function.unwrap_or_default();
                    ToolCallDelta {
                        index: call.index.unwrap_or(position),
                        id: call.id,
                        kind: Some(ToolType::Function),
                        name: function.name,
                        arguments: function.arguments,
                    }
                })
                .collect(),
            Some(calls) => typed(calls)
                .iter()
                .map(|call| call.borrowed().map_text(Cow::Borrowed))
                .collect(),
        })
    }

    /// Returns Gemini signatures with the index of the call that each one belongs to.
    pub(in crate::llm::text) fn call_signatures(
        &self,
    ) -> impl Iterator<Item = (u32, &ReasoningDetail<S>)> {
        self.reasoning_details
            .as_ref()
            .map_or(&[][..], typed)
            .iter()
            .filter(|detail| {
                detail
                    .format
                    .as_ref()
                    .is_some_and(|format| format.as_ref() == CALL_SIGNATURE)
            })
            .filter_map(|detail| Some((detail.index?, detail)))
    }

    /// Rejects output that only Chat Completions can carry.
    pub(in crate::llm::text) fn require_text(&self) -> Result<(), EncoderError> {
        if self.audio.is_some() {
            Err(EncoderError::Unsupported("audio output"))
        } else {
            Ok(())
        }
    }
}

impl ResponseMessage {
    pub(in crate::llm::text) fn reasoning(
        &self,
    ) -> Result<Few<ReasoningDetail<Cow<'_, str>>>, EncoderError> {
        read_reasoning(
            self.message.reasoning.as_ref(),
            self.message.reasoning_content.as_ref(),
            self.message.reasoning_details.as_ref(),
        )
    }

    pub(in crate::llm::text) fn owned_reasoning(
        &self,
    ) -> Result<Vec<ReasoningDetail>, EncoderError> {
        Ok(self
            .reasoning()?
            .into_iter()
            .map(|detail| detail.map_text(Cow::into_owned))
            .collect())
    }

    pub(in crate::llm::text) fn owned_calls(&self) -> Result<Vec<ToolCall>, EncoderError> {
        Ok(match &self.message.tool_calls {
            None => Vec::new(),
            Some(Collection::View(view)) => read_items::<CallInput<'_>>(view.borrowed())?
                .into_iter()
                .map(|call| {
                    let function = call.function.unwrap_or_default();
                    ToolCall {
                        id: call.id.unwrap_or_default().into_owned(),
                        kind: ToolType::Function,
                        function: FunctionCall {
                            name: function.name.unwrap_or_default().into_owned(),
                            arguments: JsonArgument::Text(
                                function.arguments.unwrap_or_default().into_owned(),
                            ),
                        },
                    }
                })
                .collect(),
            Some(calls) => typed(calls).to_vec(),
        })
    }

    /// Returns Gemini call signatures, which [`Self::owned_reasoning`] leaves out.
    pub(in crate::llm::text) fn owned_call_signatures(&self) -> Vec<ReasoningDetail> {
        self.message
            .reasoning_details
            .as_ref()
            .map_or(&[][..], typed)
            .iter()
            .filter(|detail| detail.format.as_deref() == Some(CALL_SIGNATURE))
            .cloned()
            .collect()
    }
}

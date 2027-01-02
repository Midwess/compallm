use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{Content, ReasoningDetail, ReasoningDetailContent};
use crate::llm::text::response::{Few, Finish};
use serde::Serialize;
use std::borrow::Cow;

/// One part of a candidate that is ready to write.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PartOutput<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<Cow<'a, str>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    thought: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    function_call: Option<CallOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thought_signature: Option<Cow<'a, str>>,
}

#[derive(Serialize)]
struct CallOutput {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<JsonView>,
}

impl<'a> PartOutput<'a> {
    fn text(text: Cow<'a, str>) -> Self {
        Self {
            text: Some(text),
            thought: false,
            function_call: None,
            thought_signature: None,
        }
    }

    /// Returns `None` for reasoning that only another provider can read.
    fn thought(detail: ReasoningDetail<Cow<'a, str>>) -> Option<Self> {
        let native = detail.format.as_deref() == Some("gemini");
        let (text, signature) = match detail.content {
            ReasoningDetailContent::Text { text, signature } => {
                (text, signature.filter(|_| native))
            }
            ReasoningDetailContent::Summary { summary } => (summary, None),
            ReasoningDetailContent::Encrypted { .. } => return None,
        };
        (!text.is_empty() || signature.is_some()).then_some(Self {
            text: Some(text),
            thought: true,
            function_call: None,
            thought_signature: signature,
        })
    }

    pub(super) fn call(
        name: &str,
        id: Option<&str>,
        arguments: Option<&str>,
        signature: Option<&str>,
    ) -> Self {
        Self {
            text: None,
            thought: false,
            function_call: Some(CallOutput {
                name: name.to_owned(),
                id: id.map(str::to_owned),
                args: arguments.map(|source| JsonView::from_validated(source.to_owned())),
            }),
            thought_signature: signature.map(|signature| Cow::Owned(signature.to_owned())),
        }
    }

    /// Puts the parts of one candidate in order.
    ///
    /// Gemini groups text, thoughts, and calls in the component, and `text_indices` holds the
    /// original positions of the text.
    pub(super) fn arrange<S: AsRef<str>>(
        content: Option<&'a Content<S>>,
        text_indices: &[usize],
        reasoning: Few<ReasoningDetail<Cow<'a, str>>>,
        refusal: &'a str,
        calls: Few<Self>,
    ) -> Result<Few<Self>, EncoderError> {
        let mut texts = Few::new();
        match content {
            None | Some(Content::Null) => {}
            Some(Content::Array(parts)) => {
                for part in parts {
                    texts.push(part.output_text()?);
                }
            }
            Some(Content::Object(part)) => texts.push(part.output_text()?),
            Some(Content::Text(text)) => texts.push(text.as_ref()),
            Some(Content::TextBlocksView(_)) => {
                return Err(EncoderError::Unsupported("tool result in a response"));
            }
        }
        if text_indices.len() != texts.len() {
            texts.retain(|text| !text.is_empty());
        }
        if !refusal.is_empty() {
            texts.push(refusal);
        }
        let thoughts = reasoning.into_iter().filter_map(Self::thought);
        let mut parts = Few::with_capacity(texts.len() + calls.len());
        if text_indices.len() != texts.len() {
            parts.extend(thoughts);
            parts.extend(
                texts
                    .into_iter()
                    .map(|text| Self::text(Cow::Borrowed(text))),
            );
            parts.extend(calls);
            return Ok(parts);
        }
        let mut texts = text_indices.iter().zip(texts).peekable();
        for part in thoughts.chain(calls) {
            while let Some((_, text)) = texts.next_if(|(index, _)| **index <= parts.len()) {
                parts.push(Self::text(Cow::Borrowed(text)));
            }
            parts.push(part);
        }
        parts.extend(texts.map(|(_, text)| Self::text(Cow::Borrowed(text))));
        Ok(parts)
    }
}

/// Returns the finish reason, which stays as it is when Gemini reported it.
pub(super) fn finish_reason(finish: Finish, native: Option<&str>) -> &str {
    match (finish, native) {
        (_, Some(native))
            if Finish::from(native) == finish
                && native.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') =>
        {
            native
        }
        (Finish::Stop | Finish::ToolCalls, _) => "STOP",
        (Finish::Length, _) => "MAX_TOKENS",
        (Finish::ContentFilter, _) => "SAFETY",
    }
}

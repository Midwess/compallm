use crate::llm::text::component::Content;
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(super) struct TextBlock<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    text: Option<Text<'a>>,
    #[serde(rename = "citations")]
    _citations: Option<[(); 0]>,
}

impl<'a> TryFrom<TextBlock<'a>> for &'a str {
    type Error = &'static str;

    fn try_from(block: TextBlock<'a>) -> Result<Self, Self::Error> {
        if block.kind != "text" {
            return Err("unsupported Anthropic response block");
        }
        block
            .text
            .map(|Text(text)| text)
            .ok_or("missing block text")
    }
}

pub(super) struct ContentOutput<'a, S>(pub Option<&'a Content<S>>);

#[derive(Serialize)]
pub(super) struct BlockOutput<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

impl<'a> From<&'a str> for BlockOutput<'a> {
    fn from(text: &'a str) -> Self {
        Self { kind: "text", text }
    }
}

impl<S: AsRef<str>> Serialize for ContentOutput<'_, S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use crate::llm::text::component::ObjectMessage;
        use serde::ser::SerializeSeq;
        let len = match self.0 {
            None | Some(Content::Null) => 0,
            Some(Content::Text(_) | Content::Object(_)) => 1,
            Some(Content::Array(parts)) => parts.len(),
        };
        let mut seq = serializer.serialize_seq(Some(len))?;
        let mut write = |text| seq.serialize_element(&BlockOutput { kind: "text", text });
        match self.0 {
            None | Some(Content::Null) => {}
            Some(Content::Text(text) | Content::Object(ObjectMessage::Text { text })) => {
                write(text.as_ref())?
            }
            Some(Content::Array(parts)) => {
                for ObjectMessage::Text { text } in parts {
                    write(text.as_ref())?;
                }
            }
        }
        seq.end()
    }
}

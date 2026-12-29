use super::cache_control::CacheControl;
use crate::json::{JsonView, TextOrArray};
use crate::llm::text::component::{Content, ObjectMessage};
use compallm_serde_rules::borrowed::Text;
use serde::de::DeserializeSeed;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub(in crate::llm::text::protocol::anthropic::request) struct ResultInput<'a>(pub Content<&'a str>);

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextBlockInput<'a> {
    #[serde(rename = "type")]
    _kind: Kind,
    #[serde(rename = "text", borrow)]
    _text: Text<'a>,
    #[serde(rename = "cache_control")]
    _cache_control: Option<CacheControl>,
}

struct Validate;

pub(in crate::llm::text::protocol::anthropic::request) struct SystemText<'a>(pub JsonView<&'a str>);

impl<'de: 'a, 'a> Deserialize<'de> for SystemText<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        JsonView::deserialize_collection(deserializer, Validate).map(Self)
    }
}

impl<'de> DeserializeSeed<'de> for Validate {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        compallm_serde_rules::deserialize::validate_sequence::<TextBlockInput<'de>, D>(deserializer)
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for ResultInput<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(
            match JsonView::deserialize_text_or_array(deserializer, Validate)? {
                TextOrArray::Text(text) => Content::Text(text),
                TextOrArray::Array(view, ()) => Content::TextBlocksView(view),
            },
        ))
    }
}

pub(in crate::llm::text::protocol::anthropic::request) enum ResultOutput<'a, S> {
    Text(&'a str),
    Blocks(&'a [ObjectMessage<S>]),
    View(JsonView<&'a str>),
}

impl<'a, S: AsRef<str>> TryFrom<&'a Content<S>> for ResultOutput<'a, S> {
    type Error = &'static str;

    fn try_from(value: &'a Content<S>) -> Result<Self, Self::Error> {
        match value {
            Content::Text(text) => Ok(Self::Text(text.as_ref())),
            Content::TextBlocksView(view) if view.borrowed().items().is_some() => {
                Ok(Self::View(view.borrowed()))
            }
            Content::Array(blocks)
                if blocks
                    .iter()
                    .all(|block| matches!(block, ObjectMessage::Text { .. })) =>
            {
                Ok(Self::Blocks(blocks))
            }
            Content::Object(block @ ObjectMessage::Text { .. }) => {
                Ok(Self::Blocks(std::slice::from_ref(block)))
            }
            _ => Err("unsupported Anthropic tool result content"),
        }
    }
}

impl<S: AsRef<str>> ResultOutput<'_, S> {
    pub(super) fn write_text_blocks<W: SerializeSeq>(&self, seq: &mut W) -> Result<(), W::Error> {
        #[derive(Serialize)]
        struct TextBlock<'a> {
            #[serde(rename = "type")]
            kind: Kind,
            text: &'a str,
        }
        match self {
            Self::Text(text) => seq.serialize_element(&TextBlock {
                kind: Kind::Text,
                text,
            })?,
            Self::View(view) => {
                let items = view
                    .items()
                    .ok_or_else(|| serde::ser::Error::custom("expected text blocks"))?;
                for block in items {
                    seq.serialize_element(&block)?;
                }
            }
            Self::Blocks(blocks) => {
                for block in *blocks {
                    let ObjectMessage::Text { text } = block else {
                        return Err(serde::ser::Error::custom("expected a text block"));
                    };
                    seq.serialize_element(&TextBlock {
                        kind: Kind::Text,
                        text: text.as_ref(),
                    })?;
                }
            }
        }
        Ok(())
    }
}

impl<S: AsRef<str>> Serialize for ResultOutput<'_, S> {
    fn serialize<W: Serializer>(&self, serializer: W) -> Result<W::Ok, W::Error> {
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::View(view) => view.serialize(serializer),
            Self::Blocks(blocks) => {
                let mut seq = serializer.serialize_seq(Some(blocks.len()))?;
                self.write_text_blocks(&mut seq)?;
                seq.end()
            }
        }
    }
}

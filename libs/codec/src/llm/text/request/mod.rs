pub(super) mod decoder;
pub(super) mod encoder;
pub(super) mod fallback;
pub(super) mod image;
pub(super) mod result_group;
pub(super) mod stop;

use crate::json::JsonView;
use serde::ser::{Error, SerializeSeq};

pub(super) struct TextBlocks<'a>(pub(super) JsonView<&'a str>);

impl<'a> TextBlocks<'a> {
    pub(super) fn serialize<S: serde::Serializer>(self, serializer: S) -> Result<S::Ok, S::Error> {
        let view = self.0;
        #[derive(serde::Serialize)]
        struct TextBlock<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            text: JsonView<&'a str>,
        }

        let items = || {
            view.items()
                .ok_or_else(|| S::Error::custom("expected text blocks"))
        };
        if !items()?.any(|item| {
            item.members().into_iter().flatten().any(|(key, _)| {
                // Other providers reject fields such as `cache_control` and `citations`.
                !matches!(key.as_str(), "\"type\"" | "\"text\"")
            })
        }) {
            return serde::Serialize::serialize(&view, serializer);
        }
        let mut seq = serializer.serialize_seq(None)?;
        for item in items()? {
            let text = item
                .members()
                .into_iter()
                .flatten()
                .find_map(|(key, value)| {
                    (key.decode_string(&mut [0; 4]).ok() == Some("text")).then_some(value)
                })
                .ok_or_else(|| S::Error::custom("expected a text field"))?;
            seq.serialize_element(&TextBlock { kind: "text", text })?;
        }
        seq.end()
    }
}

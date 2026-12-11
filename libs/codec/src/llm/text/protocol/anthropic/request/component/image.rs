use crate::llm::text::component::ImageSource;
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize, Serializer};

use crate::llm::text::component::image::ChatImage;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AnthropicSource<'a> {
    #[serde(rename = "type")]
    kind: SourceKind,
    #[serde(borrow)]
    media_type: Option<Text<'a>>,
    #[serde(borrow)]
    data: Option<Text<'a>>,
    #[serde(borrow)]
    url: Option<Text<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum SourceKind {
    Base64,
    Url,
}

impl<'a> TryFrom<AnthropicSource<'a>> for ImageSource<&'a str> {
    type Error = &'static str;
    fn try_from(value: AnthropicSource<'a>) -> Result<Self, Self::Error> {
        match (value.kind, value.media_type, value.data, value.url) {
            (SourceKind::Base64, Some(Text(mime)), Some(Text(data)), None)
                if mime.starts_with("image/") && !data.is_empty() =>
            {
                Ok(Self::Inline {
                    mime_type: Some(mime),
                    data,
                })
            }
            (SourceKind::Url, None, None, Some(url)) => match Self::try_from(ChatImage { url })? {
                source @ Self::Url(_) => Ok(source),
                _ => Err("expected remote image URL"),
            },
            _ => Err("invalid Anthropic image source"),
        }
    }
}

pub(super) struct AnthropicImage<'a, S>(pub &'a ImageSource<S>);
impl<S: AsRef<str>> Serialize for AnthropicImage<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        #[derive(Serialize)]
        #[serde(tag = "type", rename_all = "lowercase")]
        enum Source<'a> {
            Url { url: &'a str },
            Base64 { media_type: &'a str, data: &'a str },
        }
        match self.0 {
            ImageSource::Url(url) => Source::Url { url: url.as_ref() }.serialize(serializer),
            ImageSource::Inline {
                mime_type: Some(mime),
                data,
            } => Source::Base64 {
                media_type: mime.as_ref(),
                data: data.as_ref(),
            }
            .serialize(serializer),
            _ => Err(serde::ser::Error::custom("image MIME type required")),
        }
    }
}

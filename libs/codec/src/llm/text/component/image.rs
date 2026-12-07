use super::ImageSource;
use compallm_serde_rules::borrowed::Text;
use serde::{Deserialize, Serialize, Serializer};

#[derive(Deserialize)]
pub(in crate::llm::text) struct ChatImage<'a> {
    #[serde(borrow)]
    pub url: Text<'a>,
}

impl<'a> TryFrom<ChatImage<'a>> for ImageSource<&'a str> {
    type Error = &'static str;

    fn try_from(value: ChatImage<'a>) -> Result<Self, Self::Error> {
        let url = value.url.0;
        if let Some(inline) = url.strip_prefix("data:") {
            let (mime_type, data) = inline
                .split_once(";base64,")
                .ok_or("expected base64 image URL")?;
            if !mime_type.starts_with("image/") || data.is_empty() {
                return Err("invalid inline image");
            }
            Ok(Self::Inline {
                mime_type: Some(mime_type),
                data,
            })
        } else if url.starts_with("https://") || url.starts_with("http://") {
            Ok(Self::Url(url))
        } else {
            Err("invalid image URL")
        }
    }
}

pub(in crate::llm::text) struct ImageUrl<'a, S>(pub &'a ImageSource<S>);

impl<S: AsRef<str>> Serialize for ImageUrl<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        match self.0 {
            ImageSource::Url(url) => serializer.serialize_str(url.as_ref()),
            ImageSource::Inline {
                mime_type: Some(mime),
                data,
            } => serializer.collect_str(&format_args!(
                "data:{};base64,{}",
                mime.as_ref(),
                data.as_ref()
            )),
            ImageSource::Inline {
                mime_type: None, ..
            } => Err(serde::ser::Error::custom("image MIME type required")),
        }
    }
}

use super::{ArrayProjection, JsonDecodeError};

pub(crate) enum TextOrArray<'a, T> {
    Text(&'a str),
    Array(JsonView<&'a str>, T),
}

#[derive(Clone, Copy, Debug)]
pub struct JsonView<S = String> {
    source: S,
    validated: bool,
    projection: ArrayProjection,
}

impl<S: PartialEq> PartialEq for JsonView<S> {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.projection == other.projection
    }
}

impl<S: Eq> Eq for JsonView<S> {}

impl<'a> JsonView<&'a str> {
    pub fn deserialize_collection<'de: 'a, D, V>(
        deserializer: D,
        validation: V,
    ) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
        V: serde::de::DeserializeSeed<'de, Value = ()>,
    {
        struct CollectionVisitor<V>(V);
        impl<'de, V: serde::de::DeserializeSeed<'de, Value = ()>> serde::de::Visitor<'de>
            for CollectionVisitor<V>
        {
            type Value = JsonView<&'de str>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a validated collection")
            }
            fn visit_seq<Q: serde::de::SeqAccess<'de>>(
                self,
                mut seq: Q,
            ) -> Result<Self::Value, Q::Error> {
                use serde::de::Error;
                let source = seq
                    .next_element::<&'de str>()?
                    .ok_or_else(|| Q::Error::custom("missing collection source"))?;
                seq.next_element_seed(self.0)?
                    .ok_or_else(|| Q::Error::custom("missing collection items"))?;
                Ok(JsonView::new(source))
            }
        }
        deserializer
            .deserialize_newtype_struct("codec::json::collection", CollectionVisitor(validation))
    }

    pub fn deserialize_array<'de: 'a, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        deserializer.deserialize_newtype_struct(JSON_ARRAY_VIEW, ArrayVisitor)
    }

    pub(crate) fn deserialize_text_or_array<'de: 'a, D, V>(
        deserializer: D,
        validation: V,
    ) -> Result<TextOrArray<'a, V::Value>, D::Error>
    where
        D: serde::Deserializer<'de>,
        V: serde::de::DeserializeSeed<'de>,
    {
        struct TextOrArrayVisitor<V>(V);
        impl<'de, V: serde::de::DeserializeSeed<'de>> serde::de::Visitor<'de> for TextOrArrayVisitor<V> {
            type Value = TextOrArray<'de, V::Value>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("text or a validated array")
            }

            fn visit_borrowed_str<E: serde::de::Error>(
                self,
                text: &'de str,
            ) -> Result<Self::Value, E> {
                Ok(TextOrArray::Text(text))
            }

            fn visit_seq<Q: serde::de::SeqAccess<'de>>(
                self,
                mut seq: Q,
            ) -> Result<Self::Value, Q::Error> {
                use serde::de::Error;
                let source = seq
                    .next_element::<&'de str>()?
                    .ok_or_else(|| Q::Error::custom("missing array source"))?;
                let items = seq
                    .next_element_seed(self.0)?
                    .ok_or_else(|| Q::Error::custom("missing array items"))?;
                Ok(TextOrArray::Array(JsonView::new(source), items))
            }
        }
        deserializer.deserialize_newtype_struct(
            "codec::json::collection_or_text",
            TextOrArrayVisitor(validation),
        )
    }
    pub(crate) fn parse_object(source: &'a str) -> Option<Self> {
        let raw = serde_json::from_str::<&serde_json::value::RawValue>(source).ok()?;
        let view = Self::new(raw.get());
        view.members()?;
        Some(view)
    }

    pub(super) fn new(source: &'a str) -> Self {
        Self {
            source: source.trim_ascii(),
            validated: true,
            projection: ArrayProjection::Raw,
        }
    }

    /// Returns the source JSON, before any array projection.
    pub fn as_str(self) -> &'a str {
        self.source
    }

    pub fn members(self) -> Option<ObjectMembers<'a>> {
        if !self.validated {
            super::JsonDecoder::validate_value(self.source).ok()?;
        }
        Some(ObjectMembers {
            remaining: self.source.strip_prefix('{')?.strip_suffix('}')?,
        })
    }

    pub fn items(self) -> Option<ArrayItems<'a>> {
        if self.projection == ArrayProjection::ResponsesReasoning {
            return self.member("summary")?.items();
        }
        if !self.validated {
            super::JsonDecoder::validate_value(self.source).ok()?;
        }
        Some(ArrayItems {
            remaining: self.source.strip_prefix('[')?.strip_suffix(']')?,
            projection: self.projection,
        })
    }

    pub(crate) fn member(self, name: &str) -> Option<Self> {
        self.members()?.find_map(|(key, value)| {
            (key.decode_string(&mut [0; 32]).ok()? == name).then_some(value)
        })
    }

    pub fn decode_string<'b>(&'b self, output: &'b mut [u8]) -> Result<&'b str, JsonDecodeError> {
        compallm_serde_rules::string::decode(self.source.as_bytes(), output)
            .map_err(|_| JsonDecodeError::InvalidToken)
    }
}

impl<S: AsRef<str>> AsRef<str> for JsonView<S> {
    fn as_ref(&self) -> &str {
        self.source.as_ref()
    }
}

impl<S: AsRef<str>> JsonView<S> {
    pub(crate) fn count(&self, name: &str) -> Option<u64> {
        self.borrowed().member(name)?.as_str().parse().ok()
    }

    pub fn borrowed(&self) -> JsonView<&str> {
        JsonView {
            source: self.source.as_ref(),
            validated: self.validated,
            projection: self.projection,
        }
    }
}

#[derive(Debug)]
pub struct ObjectMembers<'a> {
    remaining: &'a str,
}

impl<'a> Iterator for ObjectMembers<'a> {
    type Item = (JsonView<&'a str>, JsonView<&'a str>);

    fn next(&mut self) -> Option<Self::Item> {
        let key = JsonView::take_value(&mut self.remaining)?;
        self.remaining = self.remaining.trim_ascii_start().strip_prefix(':')?;
        let value = JsonView::take_value(&mut self.remaining)?;
        self.remaining = self.remaining.trim_ascii_start();
        if let Some(rest) = self.remaining.strip_prefix(',') {
            self.remaining = rest;
        }
        Some((JsonView::new(key), JsonView::new(value)))
    }
}

#[derive(Debug)]
pub struct ArrayItems<'a> {
    remaining: &'a str,
    projection: ArrayProjection,
}

impl<'a> Iterator for ArrayItems<'a> {
    type Item = JsonView<&'a str>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let value = JsonView::new(JsonView::take_value(&mut self.remaining)?);
            self.remaining = self.remaining.trim_ascii_start();
            if let Some(rest) = self.remaining.strip_prefix(',') {
                self.remaining = rest;
            }
            if self.projection.includes(value) {
                return Some(value);
            }
        }
    }
}

impl JsonView<&str> {
    fn take_value<'a>(remaining: &mut &'a str) -> Option<&'a str> {
        let source = remaining.trim_ascii_start();
        let first = *source.as_bytes().first()?;
        let container = matches!(first, b'{' | b'[');
        let mut depth = 0usize;
        let mut string = false;
        let mut escaped = false;
        for (position, byte) in source.bytes().enumerate() {
            if string {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    string = false;
                    if !container {
                        let end = position + 1;
                        *remaining = &source[end..];
                        return Some(&source[..end]);
                    }
                }
                continue;
            }
            match byte {
                b'"' => string = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' if container => {
                    depth -= 1;
                    if depth == 0 {
                        let end = position + 1;
                        *remaining = &source[end..];
                        return Some(&source[..end]);
                    }
                }
                b',' | b':' | b' ' | b'\t' | b'\r' | b'\n' if !container => {
                    *remaining = &source[position..];
                    return Some(&source[..position]);
                }
                _ => {}
            }
        }
        *remaining = "";
        Some(source)
    }
}

impl<S> JsonView<S> {
    pub(crate) fn projected(mut self, projection: ArrayProjection) -> Self {
        self.projection = projection;
        self
    }

    pub(crate) fn projection(&self) -> ArrayProjection {
        self.projection
    }

    pub(super) fn retain_source<T>(self, retain: impl FnOnce(S) -> T) -> JsonView<T> {
        JsonView {
            source: retain(self.source),
            validated: self.validated,
            projection: self.projection,
        }
    }
    pub(crate) fn from_validated(source: S) -> Self {
        Self {
            source,
            validated: true,
            projection: ArrayProjection::Raw,
        }
    }
    pub fn map_text<T>(self, mut convert: impl FnMut(S) -> T) -> JsonView<T> {
        JsonView {
            source: convert(self.source),
            validated: false,
            projection: self.projection,
        }
    }
}

impl<S: AsRef<str>> serde::Serialize for JsonView<S> {
    fn serialize<T: serde::Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        if self.projection != ArrayProjection::Raw {
            return ArrayProjection::serialize_collection_view(self.borrowed(), serializer);
        }
        if self.validated {
            compallm_serde_rules::serialize::serialize_validated_raw(self.as_ref(), serializer)
        } else {
            compallm_serde_rules::serialize::serialize_raw(self, serializer)
        }
    }
}

impl<'a> TryFrom<&'a str> for JsonView<&'a str> {
    type Error = JsonDecodeError;
    fn try_from(source: &'a str) -> Result<Self, Self::Error> {
        super::JsonDecoder::validate_value(source)?;
        Ok(Self::new(source))
    }
}

impl TryFrom<String> for JsonView {
    type Error = JsonDecodeError;
    fn try_from(source: String) -> Result<Self, Self::Error> {
        super::JsonDecoder::validate_value(&source)?;
        Ok(Self {
            source,
            validated: true,
            projection: ArrayProjection::Raw,
        })
    }
}

impl<'de: 'a, 'a> serde::Deserialize<'de> for JsonView<&'a str> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_newtype_struct(JSON_VIEW, ViewVisitor)
    }
}

pub(super) const JSON_VIEW: &str = "codec::json::view";
pub(super) const JSON_OBJECT_VIEW: &str = "codec::json::object_view";
pub(super) const JSON_ARRAY_VIEW: &str = "codec::json::array_view";

struct ArrayVisitor;

impl<'de> serde::de::Visitor<'de> for ArrayVisitor {
    type Value = JsonView<&'de str>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a validated JSON array view")
    }

    fn visit_borrowed_str<E: serde::de::Error>(self, source: &'de str) -> Result<Self::Value, E> {
        let view = JsonView::new(source);
        if view.items().is_none() {
            return Err(E::custom("expected JSON array"));
        }
        Ok(view)
    }
}

pub(super) struct ViewVisitor;
impl<'de> serde::de::Visitor<'de> for ViewVisitor {
    type Value = JsonView<&'de str>;
    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a validated JSON object view")
    }
    fn visit_borrowed_str<E: serde::de::Error>(self, source: &'de str) -> Result<Self::Value, E> {
        let view = JsonView::new(source);
        if view.members().is_none() {
            return Err(E::custom("expected JSON object"));
        }
        Ok(view)
    }
}

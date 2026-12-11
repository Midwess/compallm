use super::encoder::RequestEncodeError;
use crate::json::JsonView;
use crate::llm::text::component::Stop;

impl Stop<&str> {
    pub(in crate::llm::text) fn read_stops<'de, D: serde::Deserializer<'de>>(
        de: D,
        limit: usize,
    ) -> Result<Option<JsonView<&'de str>>, D::Error> {
        let view = JsonView::deserialize_array(de)?;
        let mut count = 0;
        let mut scratch = [0; 4096];
        for item in view.items().into_iter().flatten() {
            count += 1;
            if count > limit
                || item
                    .decode_string(&mut scratch)
                    .map_err(serde::de::Error::custom)?
                    .is_empty()
            {
                return Err(serde::de::Error::custom("invalid stop sequences"));
            }
        }
        Ok(Some(view))
    }
}

impl Stop<()> {
    pub(in crate::llm::text) fn retain_stops<S: AsRef<str>>(
        stop: &Stop<S>,
        scratch: &mut Vec<u8>,
        limit: usize,
    ) -> Result<(), RequestEncodeError> {
        scratch.clear();
        match stop {
            Stop::Null => return Ok(()),
            Stop::Text(text) if !text.as_ref().is_empty() => {
                serde_json::to_writer(&mut *scratch, &[text.as_ref()])
            }
            Stop::Array(values)
                if values.len() <= limit && values.iter().all(|v| !v.as_ref().is_empty()) =>
            {
                scratch.push(b'[');
                for (i, value) in values.iter().enumerate() {
                    if i != 0 {
                        scratch.push(b',');
                    }
                    serde_json::to_writer(&mut *scratch, value.as_ref())
                        .map_err(|_| RequestEncodeError::InvalidState)?;
                }
                scratch.push(b']');
                Ok(())
            }
            Stop::ArrayView(view) => {
                let mut decoded = [0; 4096];
                for (index, item) in view
                    .borrowed()
                    .items()
                    .ok_or(RequestEncodeError::InvalidState)?
                    .enumerate()
                {
                    if index >= limit
                        || item
                            .decode_string(&mut decoded)
                            .map_err(|_| RequestEncodeError::InvalidState)?
                            .is_empty()
                    {
                        return Err(RequestEncodeError::InvalidState);
                    }
                }
                scratch.extend_from_slice(view.as_ref().as_bytes());
                Ok(())
            }
            _ => return Err(RequestEncodeError::InvalidState),
        }
        .map_err(|_| RequestEncodeError::InvalidState)
    }
}

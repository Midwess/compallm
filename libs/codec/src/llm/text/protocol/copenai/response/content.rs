use crate::llm::text::component::{Content, ObjectMessage};
use serde::{Serialize, Serializer};
use std::fmt;

pub(in crate::llm::text::protocol::copenai) struct ChatText<'a, S>(pub &'a Content<S>);

impl<S: AsRef<str>> Serialize for ChatText<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        match self.0 {
            Content::Text(text) => serializer.serialize_str(text.as_ref()),
            Content::Array(parts)
                if parts
                    .iter()
                    .any(|part| matches!(part, ObjectMessage::Text { .. })) =>
            {
                serializer.collect_str(&Joined(parts))
            }
            Content::Object(ObjectMessage::Text { text }) => {
                serializer.serialize_str(text.as_ref())
            }
            _ => serializer.serialize_none(),
        }
    }
}

struct Joined<'a, S>(&'a [ObjectMessage<S>]);

impl<S: AsRef<str>> fmt::Display for Joined<'_, S> {
    fn fmt(&self, writer: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in self.0 {
            if let ObjectMessage::Text { text } = part {
                writer.write_str(text.as_ref())?;
            }
        }
        Ok(())
    }
}

use crate::json::JsonView;
use serde::{Serialize, Serializer, ser::SerializeMap};

pub(in crate::llm::text::protocol::openai_response::request) struct RawCall<'a>(
    pub JsonView<&'a str>,
);
impl Serialize for RawCall<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let function = self.0.member("function").unwrap_or(self.0);
        let mut map = serializer.serialize_map(Some(4))?;
        map.serialize_entry("type", "function_call")?;
        map.serialize_entry(
            "call_id",
            &self
                .0
                .member("id")
                .ok_or_else(|| S::Error::custom("missing id"))?,
        )?;
        map.serialize_entry(
            "name",
            &function
                .member("name")
                .ok_or_else(|| S::Error::custom("missing name"))?,
        )?;
        let arguments = function
            .member("arguments")
            .or_else(|| function.member("input"))
            .ok_or_else(|| S::Error::custom("missing arguments"))?;
        if arguments.as_str().starts_with('"') {
            map.serialize_entry("arguments", &arguments)?;
        } else {
            map.serialize_entry("arguments", arguments.as_str())?;
        }
        map.end()
    }
}

pub(super) struct FlatTool<'a>(pub JsonView<&'a str>);
impl Serialize for FlatTool<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let function = self.0.member("function").unwrap_or(self.0);
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("type", "function")?;
        map.serialize_entry(
            "name",
            &function
                .member("name")
                .ok_or_else(|| S::Error::custom("missing name"))?,
        )?;
        for name in ["description", "parameters", "strict"] {
            if let Some(value) = function.member(name).or_else(|| {
                (name == "parameters")
                    .then(|| function.member("input_schema"))
                    .flatten()
            }) {
                map.serialize_entry(name, &value)?;
            }
        }
        map.end()
    }
}

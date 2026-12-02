use crate::json::JsonView;
use crate::llm::text::component::{Collection, FunctionDefinition, ToolDefinition, ToolType};
use compallm_serde_rules::borrowed::{Text, nonempty};
use serde::ser::{Error, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
#[derive(Serialize)]
struct ToolFields<'a> {
    name: JsonView<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<JsonView<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    strict: Option<JsonView<&'a str>>,
}

fn fields<'a>(
    tool: JsonView<&'a str>,
    schema_key: &str,
) -> Option<(ToolFields<'a>, JsonView<&'a str>)> {
    let (mut name, mut description, mut strict, mut schema) = (None, None, None, None);
    for (key, value) in tool.members()? {
        let mut scratch = [0; 16];
        match key.decode_string(&mut scratch).ok()? {
            "name" => name = Some(value),
            "description" if value.as_ref() != "null" => description = Some(value),
            "strict" if value.as_ref() != "null" => strict = Some(value),
            key if key == schema_key => schema = Some(value),
            _ => {}
        }
    }
    let schema = schema?;
    schema.members()?;
    Some((
        ToolFields {
            name: name?,
            description,
            strict,
        },
        schema,
    ))
}

#[derive(Serialize)]
struct CanonicalTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: CanonicalFunction<'a>,
}

#[derive(Serialize)]
struct CanonicalFunction<'a> {
    #[serde(flatten)]
    fields: ToolFields<'a>,
    parameters: JsonView<&'a str>,
}

pub(super) fn normalize_tools(
    source: JsonView<&str>,
    out: &mut Vec<u8>,
) -> Result<(), &'static str> {
    out.clear();
    out.push(b'[');
    for (index, item) in source.items().ok_or("expected tool array")?.enumerate() {
        if index != 0 {
            out.push(b',');
        }
        let (fields, parameters) = fields(item, "input_schema").ok_or("invalid Anthropic tool")?;
        #[cfg(feature = "copy-profile")]
        crate::json::copy_profile::record_normalized_input(
            fields.name.as_ref().len()
                + parameters.as_ref().len()
                + fields
                    .description
                    .as_ref()
                    .map_or(0, |value| value.as_ref().len())
                + fields
                    .strict
                    .as_ref()
                    .map_or(0, |value| value.as_ref().len()),
        );
        let tool = CanonicalTool {
            kind: "function",
            function: CanonicalFunction { fields, parameters },
        };
        serde_json::to_writer(&mut *out, &tool)
            .map_err(|_| "failed to normalize Anthropic tool")?;
    }
    out.push(b']');
    Ok(())
}

fn write_tools<S: SerializeSeq>(seq: &mut S, view: JsonView<&str>) -> Result<(), S::Error> {
    #[derive(Serialize)]
    struct Tool<'a> {
        #[serde(flatten)]
        fields: ToolFields<'a>,
        input_schema: JsonView<&'a str>,
    }

    for item in view
        .items()
        .ok_or_else(|| S::Error::custom("expected tool array"))?
    {
        let mut function = None;
        let mut is_function = false;
        for (key, value) in item
            .members()
            .ok_or_else(|| S::Error::custom("expected tool object"))?
        {
            let mut scratch = [0; 8];
            match key.decode_string(&mut scratch).ok() {
                Some("type") => {
                    is_function = value
                        .decode_string(&mut [0; 8])
                        .is_ok_and(|kind| kind == "function")
                }
                Some("function") => function = Some(value),
                _ => {}
            }
        }
        let (fields, input_schema) = function
            .filter(|_| is_function)
            .and_then(|item| fields(item, "parameters"))
            .ok_or_else(|| S::Error::custom("invalid Anthropic tool"))?;
        seq.serialize_element(&Tool {
            fields,
            input_schema,
        })?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::llm::text::protocol::anthropic::request) struct ToolInput<'a> {
    #[serde(borrow, deserialize_with = "nonempty")]
    name: &'a str,
    #[serde(borrow)]
    description: Option<Text<'a>>,
    #[serde(borrow)]
    input_schema: JsonView<&'a str>,
    strict: Option<bool>,
}

impl<'a> From<ToolInput<'a>> for ToolDefinition<&'a str> {
    fn from(value: ToolInput<'a>) -> Self {
        Self {
            kind: ToolType::Function,
            function: FunctionDefinition {
                name: value.name,
                description: value.description.map(|text| text.0),
                parameters: Some(value.input_schema),
                strict: value.strict,
            },
        }
    }
}

#[derive(Serialize)]
#[serde(bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::anthropic::request) struct ToolOutput<'a, S: AsRef<str>> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    input_schema: &'a JsonView<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    strict: Option<bool>,
}

impl<'a, S: AsRef<str>> TryFrom<&'a ToolDefinition<S>> for ToolOutput<'a, S> {
    type Error = ();

    fn try_from(value: &'a ToolDefinition<S>) -> Result<Self, Self::Error> {
        let function = &value.function;
        let input_schema = function.parameters.as_ref().ok_or(())?;
        if function.name.as_ref().is_empty() || input_schema.borrowed().members().is_none() {
            return Err(());
        }
        Ok(Self {
            name: function.name.as_ref(),
            description: function.description.as_ref().map(AsRef::as_ref),
            input_schema,
            strict: function.strict,
        })
    }
}

pub(in crate::llm::text::protocol::anthropic::request) struct ToolsInput<'a>(pub JsonView<&'a str>);

impl<'de> Deserialize<'de> for ToolsInput<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Validate;
        impl<'de> serde::de::DeserializeSeed<'de> for Validate {
            type Value = ();
            fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
                compallm_serde_rules::deserialize::validate_sequence::<ToolInput<'de>, D>(
                    deserializer,
                )
            }
        }
        JsonView::deserialize_collection(deserializer, Validate).map(Self)
    }
}

pub(in crate::llm::text::protocol::anthropic::request) struct ToolsOutput<'a, S>(
    pub &'a Collection<ToolDefinition<S>, S>,
);

impl<S: AsRef<str>> Serialize for ToolsOutput<'_, S> {
    fn serialize<R: Serializer>(&self, serializer: R) -> Result<R::Ok, R::Error> {
        let tools = match self.0 {
            Collection::Single(tool) => std::slice::from_ref(tool),
            Collection::Owned(tools) => tools,

            Collection::View(view) => {
                let mut seq = serializer.serialize_seq(None)?;
                write_tools(&mut seq, view.borrowed())?;
                return seq.end();
            }
        };
        let mut seq = serializer.serialize_seq(Some(tools.len()))?;
        for tool in tools {
            seq.serialize_element(
                &ToolOutput::try_from(tool)
                    .map_err(|()| R::Error::custom("invalid Anthropic tool"))?,
            )?;
        }
        seq.end()
    }
}

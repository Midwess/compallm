use super::super::super::parts::Items;
use crate::json::JsonView;
use crate::llm::text::component::{
    Collection, FunctionDefinition, ToolChoice, ToolDefinition, ToolType,
};
use compallm_serde_rules::borrowed::Text;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ToolGroup<'a> {
    #[serde(default, borrow)]
    function_declarations: Items<Declaration<'a>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Declaration<'a> {
    #[serde(borrow, deserialize_with = "compallm_serde_rules::borrowed::nonempty")]
    name: &'a str,
    #[serde(
        borrow,
        default,
        deserialize_with = "compallm_serde_rules::borrowed::optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    description: Option<&'a str>,
    #[serde(borrow, alias = "parameters", skip_serializing_if = "Option::is_none")]
    parameters_json_schema: Option<JsonView<&'a str>>,
}

pub(in crate::llm::text::protocol::gemini::request) struct ToolsInput<'a>(
    pub Option<Collection<ToolDefinition<&'a str>, &'a str>>,
);

impl<'de: 'a, 'a> Deserialize<'de> for ToolsInput<'a> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Groups;
        impl<'de> serde::de::Visitor<'de> for Groups {
            type Value = ToolsInput<'de>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Gemini tool groups")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut tools = Items::default();
                while let Some(group) = seq.next_element::<ToolGroup<'de>>()? {
                    for declaration in group.function_declarations.into_iter() {
                        // Upper-case type names belong to Google's own schema dialect.
                        if declaration
                            .parameters_json_schema
                            .is_some_and(|schema| schema.as_str().contains("\"OBJECT\""))
                        {
                            return Err(serde::de::Error::custom("expected JSON Schema"));
                        }
                        tools.push(ToolDefinition {
                            kind: ToolType::Function,
                            function: FunctionDefinition {
                                name: declaration.name,
                                description: declaration.description,
                                parameters: declaration.parameters_json_schema,
                                strict: None,
                            },
                        });
                    }
                }
                Ok(ToolsInput(tools.collection()))
            }
        }
        de.deserialize_seq(Groups)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase", bound(serialize = "S: AsRef<str>"))]
pub(in crate::llm::text::protocol::gemini::request) struct Tool<'a, S> {
    function_declarations: Declarations<'a, S>,
}

struct Declarations<'a, S>(&'a Collection<ToolDefinition<S>, S>);

impl<'a, S> Tool<'a, S> {
    pub fn new(tools: &'a Collection<ToolDefinition<S>, S>) -> Self {
        Self {
            function_declarations: Declarations(tools),
        }
    }
}

impl<S: AsRef<str>> Serialize for Declarations<'_, S> {
    fn serialize<R: Serializer>(&self, serializer: R) -> Result<R::Ok, R::Error> {
        use serde::ser::Error;
        let mut seq = serializer.serialize_seq(None)?;
        let typed = match self.0 {
            Collection::Single(tool) => std::slice::from_ref(tool),
            Collection::Owned(tools) => tools,
            Collection::View(view) => {
                #[derive(Serialize)]
                #[serde(rename_all = "camelCase")]
                struct Raw<'a> {
                    name: JsonView<&'a str>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    description: Option<JsonView<&'a str>>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    parameters_json_schema: Option<JsonView<&'a str>>,
                }
                for tool in view
                    .borrowed()
                    .items()
                    .ok_or_else(|| R::Error::custom("expected tool array"))?
                {
                    let function = tool.member("function").unwrap_or(tool);
                    let name = function
                        .member("name")
                        .ok_or_else(|| R::Error::custom("missing tool name"))?;
                    let description = function
                        .member("description")
                        .filter(|value| value.as_str() != "null");
                    let parameters_json_schema = function
                        .member("parameters")
                        .or_else(|| function.member("input_schema"))
                        .filter(|value| value.as_str() != "null");
                    if parameters_json_schema.is_some_and(|view| view.members().is_none()) {
                        return Err(R::Error::custom("expected tool parameter object"));
                    }
                    seq.serialize_element(&Raw {
                        name,
                        description,
                        parameters_json_schema,
                    })?;
                }
                return seq.end();
            }
        };
        for tool in typed {
            let function = &tool.function;
            let name = function.name.as_ref();
            let parameters_json_schema = function.parameters.as_ref().map(JsonView::borrowed);
            if name.is_empty()
                || parameters_json_schema.is_some_and(|schema| schema.members().is_none())
            {
                return Err(R::Error::custom("invalid Gemini function declaration"));
            }
            seq.serialize_element(&Declaration {
                name,
                description: function.description.as_ref().map(AsRef::as_ref),
                parameters_json_schema,
            })?;
        }
        seq.end()
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::llm::text::protocol::gemini::request) struct ToolConfig<'a> {
    #[serde(borrow)]
    function_calling_config: FunctionCallingConfig<'a>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FunctionCallingConfig<'a> {
    mode: Mode,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    allowed_function_names: Option<[Name<'a>; 1]>,
}

#[derive(Serialize)]
#[serde(transparent)]
struct Name<'a>(&'a str);

impl<'de: 'a, 'a> Deserialize<'de> for Name<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Text::deserialize(deserializer).map(|text| Self(text.0))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Mode {
    Auto,
    None,
    Any,
}

impl<'a> TryFrom<ToolConfig<'a>> for ToolChoice<&'a str> {
    type Error = &'static str;

    fn try_from(value: ToolConfig<'a>) -> Result<Self, Self::Error> {
        let config = value.function_calling_config;
        Ok(match (config.mode, config.allowed_function_names) {
            (Mode::Auto, None) => Self::Auto,
            (Mode::None, None) => Self::None,
            (Mode::Any, None) => Self::Required,
            (Mode::Any, Some([Name(name)])) if !name.is_empty() => Self::Function(name),
            _ => return Err("unsupported Gemini tool choice"),
        })
    }
}

impl<'a, S: AsRef<str>> TryFrom<&'a ToolChoice<S>> for ToolConfig<'a> {
    type Error = ();

    fn try_from(value: &'a ToolChoice<S>) -> Result<Self, Self::Error> {
        let (mode, allowed_function_names) = match value {
            ToolChoice::Auto => (Mode::Auto, None),
            ToolChoice::None => (Mode::None, None),
            ToolChoice::Required => (Mode::Any, None),
            ToolChoice::Function(name) if !name.as_ref().is_empty() => {
                (Mode::Any, Some([Name(name.as_ref())]))
            }
            ToolChoice::Function(_) => return Err(()),
        };
        Ok(Self {
            function_calling_config: FunctionCallingConfig {
                mode,
                allowed_function_names,
            },
        })
    }
}

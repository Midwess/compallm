use super::identity::Calls;
use crate::json::JsonView;
use crate::llm::text::component::{Collection, ToolCall};
use serde::de::DeserializeSeed;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeCall<'a> {
    #[serde(rename = "type")]
    _kind: Option<Kind>,
    #[serde(rename = "function", borrow)]
    _function: NativeFunction<'a>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Function,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeFunction<'a> {
    #[serde(rename = "index")]
    _index: Option<u32>,
    #[serde(
        rename = "name",
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::nonempty"
    )]
    _name: &'a str,
    #[serde(rename = "arguments", borrow)]
    _arguments: JsonView<&'a str>,
}

pub(super) struct NativeCalls<'a>(JsonView<&'a str>);

impl<'de: 'a, 'a> Deserialize<'de> for NativeCalls<'a> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Validate;
        impl<'de> DeserializeSeed<'de> for Validate {
            type Value = ();
            fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<(), D::Error> {
                compallm_serde_rules::deserialize::validate_sequence::<NativeCall<'de>, D>(de)
            }
        }
        JsonView::deserialize_collection(de, Validate).map(Self)
    }
}

#[derive(Deserialize)]
struct NativeObject<'a> {
    #[serde(borrow)]
    function: NativeFields<'a>,
}

#[derive(Deserialize)]
struct NativeFields<'a> {
    #[serde(borrow)]
    name: &'a RawValue,
    arguments: &'a RawValue,
}

impl<'a> NativeCalls<'a> {
    pub(super) fn project(
        self,
        calls: &'a mut Calls,
        scratch: &'a mut Vec<u8>,
    ) -> Result<Option<Collection<ToolCall<&'a str>, &'a str>>, &'static str> {
        let mut items = self
            .0
            .items()
            .ok_or("invalid Ollama tool calls")?
            .peekable();
        if items.peek().is_none() {
            return Ok(None);
        }
        #[derive(Serialize)]
        struct Call<'a> {
            id: &'a str,
            #[serde(rename = "type")]
            kind: Kind,
            function: Function<'a>,
        }
        #[derive(Serialize)]
        struct Function<'a> {
            name: &'a RawValue,
            arguments: &'a str,
        }
        scratch.clear();
        scratch.push(b'[');
        while let Some(item) = items.next() {
            let call: NativeObject<'_> =
                serde_json::from_str(item.as_str()).map_err(|_| "invalid Ollama tool call")?;
            let mut name_buffer = [0; 4096];
            let name = compallm_serde_rules::string::decode(
                call.function.name.get().as_bytes(),
                &mut name_buffer,
            )
            .map_err(|_| "invalid Ollama tool name")?;
            let index = calls.insert(None, name)?;
            let value = Call {
                id: calls.id(index),
                kind: Kind::Function,
                function: Function {
                    name: call.function.name,
                    arguments: call.function.arguments.get(),
                },
            };
            serde_json::to_writer(&mut *scratch, &value)
                .map_err(|_| "cannot normalize Ollama tool call")?;
            if items.peek().is_some() {
                scratch.push(b',');
            }
        }
        scratch.push(b']');
        let text = std::str::from_utf8(scratch).map_err(|_| "invalid Ollama tool JSON")?;
        Ok(Some(Collection::View(JsonView::from_validated(text))))
    }
}

pub(super) struct OutputCalls<'a, S>(pub &'a Collection<ToolCall<S>, S>);

impl<S: AsRef<str>> OutputCalls<'_, S> {
    pub fn each(
        &self,
        mut visit: impl FnMut(usize, &str, &str, &str) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let typed = match self.0 {
            Collection::Single(call) => std::slice::from_ref(call),
            Collection::Owned(calls) => calls,
            Collection::View(view) => {
                #[derive(Deserialize)]
                struct Call<'a> {
                    #[serde(borrow)]
                    id: &'a RawValue,
                    function: NativeFields<'a>,
                }
                for (index, item) in view
                    .borrowed()
                    .items()
                    .ok_or("invalid tool array")?
                    .enumerate()
                {
                    let (id, name, raw) =
                        if view.projection() == crate::json::ArrayProjection::ToolUse {
                            (
                                item.member("id").ok_or("missing tool ID")?.as_str(),
                                item.member("name").ok_or("missing tool name")?.as_str(),
                                item.member("input").ok_or("missing tool input")?.as_str(),
                            )
                        } else {
                            let call: Call<'_> = serde_json::from_str(item.as_str())
                                .map_err(|_| "invalid tool call")?;
                            (
                                call.id.get(),
                                call.function.name.get(),
                                call.function.arguments.get(),
                            )
                        };
                    let mut id_buffer = [0; 4096];
                    let mut name_buffer = [0; 4096];
                    let mut args = [0; 4096];
                    let id = compallm_serde_rules::string::decode(id.as_bytes(), &mut id_buffer)
                        .map_err(|_| "invalid tool ID")?;
                    let name =
                        compallm_serde_rules::string::decode(name.as_bytes(), &mut name_buffer)
                            .map_err(|_| "invalid tool name")?;
                    let arguments = if raw.starts_with('"') {
                        compallm_serde_rules::string::decode(raw.as_bytes(), &mut args)
                            .map_err(|_| "invalid tool arguments")?
                    } else {
                        raw
                    };
                    visit(index, id, name, arguments)?;
                }
                return Ok(());
            }
        };
        for (index, call) in typed.iter().enumerate() {
            visit(
                index,
                call.id.as_ref(),
                call.function.name.as_ref(),
                call.function.arguments.as_ref(),
            )?;
        }
        Ok(())
    }
}

impl<S: AsRef<str>> Serialize for OutputCalls<'_, S> {
    fn serialize<R: Serializer>(&self, serializer: R) -> Result<R::Ok, R::Error> {
        #[derive(Serialize)]
        struct Call<'a> {
            #[serde(rename = "type")]
            kind: Kind,
            function: Function<'a>,
        }
        #[derive(Serialize)]
        struct Function<'a> {
            index: usize,
            name: &'a str,
            arguments: JsonView<&'a str>,
        }
        let mut seq = serializer.serialize_seq(None)?;
        let mut error = None;
        self.each(|index, id, name, args| {
            if id.is_empty() || name.is_empty() {
                return Err("missing tool identity");
            }
            let arguments = JsonView::parse_object(args).ok_or("expected tool argument object")?;
            seq.serialize_element(&Call {
                kind: Kind::Function,
                function: Function {
                    index,
                    name,
                    arguments,
                },
            })
            .map_err(|value| {
                error = Some(value);
                "cannot write Ollama tool call"
            })
        })
        .map_err(|reason| error.unwrap_or_else(|| serde::ser::Error::custom(reason)))?;
        seq.end()
    }
}

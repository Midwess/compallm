use crate::json::JsonView;
use crate::llm::text::component::ResponseTiming;
use compallm_serde_rules::borrowed::Text;
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Document<'a> {
    #[serde(borrow)]
    pub(super) model: Option<Text<'a>>,
    #[serde(borrow)]
    pub(super) message: Option<Assistant<'a>>,
    #[serde(borrow)]
    pub(super) error: Option<Text<'a>>,
    pub(super) done: Option<bool>,
    #[serde(borrow)]
    pub(super) done_reason: Option<Text<'a>>,
    pub(super) prompt_eval_count: Option<u64>,
    pub(super) eval_count: Option<u64>,
    total_duration: Option<u64>,
    load_duration: Option<u64>,
    prompt_eval_duration: Option<u64>,
    eval_duration: Option<u64>,
}

impl Document<'_> {
    pub(super) fn timing(&self) -> ResponseTiming {
        ResponseTiming {
            total_duration: self.total_duration,
            load_duration: self.load_duration,
            prompt_eval_duration: self.prompt_eval_duration,
            eval_duration: self.eval_duration,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Assistant<'a> {
    pub(super) role: AssistantRole,
    #[serde(borrow)]
    pub(super) content: Text<'a>,
    #[serde(borrow)]
    pub(super) thinking: Option<Text<'a>>,
    #[serde(borrow, default, deserialize_with = "Calls::read_calls")]
    pub(super) tool_calls: Calls<'a>,
}

#[derive(Default)]
pub(super) enum Calls<'a> {
    #[default]
    Empty,
    Single(Call<'a>),
    Multiple(Vec<Call<'a>>),
}

#[derive(Deserialize)]
pub(super) struct Call<'a> {
    #[serde(borrow)]
    pub id: Option<Text<'a>>,
    #[serde(borrow)]
    pub function: Function<'a>,
}

#[derive(Deserialize)]
pub(super) struct Function<'a> {
    pub index: Option<u32>,
    #[serde(borrow, deserialize_with = "compallm_serde_rules::borrowed::nonempty")]
    pub name: &'a str,
    #[serde(borrow)]
    pub arguments: JsonView<&'a str>,
}

impl Calls<'_> {
    fn read_calls<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Calls<'de>, D::Error> {
        struct Read;
        impl<'de> serde::de::Visitor<'de> for Read {
            type Value = Calls<'de>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an array of Ollama tool calls")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let Some(first) = seq.next_element()? else {
                    return Ok(Calls::Empty);
                };
                let Some(second) = seq.next_element()? else {
                    return Ok(Calls::Single(first));
                };
                let mut calls = vec![first, second];
                while let Some(call) = seq.next_element()? {
                    calls.push(call);
                }
                Ok(Calls::Multiple(calls))
            }
        }
        de.deserialize_seq(Read)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum AssistantRole {
    Assistant,
}

impl Document<'_> {
    pub(super) fn normalize_reason(reason: &str) -> &str {
        match reason {
            "load" | "unload" => "stop",
            other => other,
        }
    }
}

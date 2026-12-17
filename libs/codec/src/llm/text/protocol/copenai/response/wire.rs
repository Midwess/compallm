use crate::json::JsonView;
use crate::llm::text::component::{
    Collection, PromptTokensDetails, ResponseError, ResponseUsage, Role,
};
use serde::de::{DeserializeSeed, Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_with::DeserializeAs;
use std::{fmt, marker::PhantomData};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RoleWire {
    System,
    Developer,
    User,
    Assistant,
    Tool,
}

impl From<RoleWire> for Role {
    fn from(role: RoleWire) -> Self {
        match role {
            RoleWire::System => Self::System,
            RoleWire::Developer => Self::Developer,
            RoleWire::User => Self::User,
            RoleWire::Assistant => Self::Assistant,
            RoleWire::Tool => Self::Tool,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct UsageWire<'a> {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
    cost: Option<f64>,
    is_byok: Option<bool>,
    #[serde(borrow)]
    prompt_tokens_details: Option<JsonView<&'a str>>,
    #[serde(borrow)]
    completion_tokens_details: Option<JsonView<&'a str>>,
    #[serde(borrow)]
    cost_details: Option<JsonView<&'a str>>,
}

impl<'a> From<UsageWire<'a>> for ResponseUsage<&'a str> {
    fn from(wire: UsageWire<'a>) -> Self {
        Self {
            prompt_tokens: wire.prompt_tokens,
            completion_tokens: wire.completion_tokens,
            total_tokens: wire.total_tokens,
            cost: wire.cost,
            is_byok: wire.is_byok,
            prompt_tokens_details: wire
                .prompt_tokens_details
                .map(PromptTokensDetails::Reported),
            completion_tokens_details: wire.completion_tokens_details,
            timing: Default::default(),
            cost_details: wire.cost_details,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ErrorWire<'a> {
    code: u32,
    message: &'a str,
    #[serde(borrow)]
    metadata: Option<JsonView<&'a str>>,
}

impl<'a> From<ErrorWire<'a>> for ResponseError<&'a str> {
    fn from(wire: ErrorWire<'a>) -> Self {
        Self {
            code: wire.code,
            message: wire.message,
            metadata: wire.metadata,
        }
    }
}

pub(super) struct ArrayWire<W>(PhantomData<W>);
struct Items<'a, T, W>(&'a mut Option<T>, PhantomData<W>);

impl<'de, T, W> DeserializeAs<'de, Collection<T, &'de str>> for ArrayWire<W>
where
    W: Deserialize<'de>,
    T: TryFrom<W>,
    T::Error: fmt::Display,
{
    fn deserialize_as<D: Deserializer<'de>>(
        decoder: D,
    ) -> Result<Collection<T, &'de str>, D::Error> {
        let mut single = None;
        let view = JsonView::deserialize_collection(decoder, Items(&mut single, PhantomData::<W>))?;
        Ok(single.map_or(Collection::View(view), Collection::Single))
    }
}

impl<'de, T, W> DeserializeSeed<'de> for Items<'_, T, W>
where
    W: Deserialize<'de>,
    T: TryFrom<W>,
    T::Error: fmt::Display,
{
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, decoder: D) -> Result<(), D::Error> {
        decoder.deserialize_seq(self)
    }
}

impl<'de, T, W> Visitor<'de> for Items<'_, T, W>
where
    W: Deserialize<'de>,
    T: TryFrom<W>,
    T::Error: fmt::Display,
{
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a chat response array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        if let Some(first) = seq.next_element::<W>()? {
            let first = T::try_from(first).map_err(A::Error::custom)?;
            if let Some(second) = seq.next_element::<W>()? {
                T::try_from(second).map_err(A::Error::custom)?;
                while let Some(item) = seq.next_element::<W>()? {
                    T::try_from(item).map_err(A::Error::custom)?;
                }
            } else {
                *self.0 = Some(first);
            }
        }
        Ok(())
    }
}

pub(super) struct UsageOutput<'a, S>(pub &'a ResponseUsage<S>);

impl<S: Serialize + AsRef<str>> Serialize for UsageOutput<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        if self.0.cost.is_some_and(|value| !value.is_finite()) {
            return Err(serde::ser::Error::custom("usage cost must be finite"));
        }
        SerializeUsage::serialize(self.0, serializer)
    }
}

#[derive(Serialize)]
#[serde(remote = "ResponseUsage")]
struct SerializeUsage<S: AsRef<str>> {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_byok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_tokens_details: Option<PromptTokensDetails<S>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completion_tokens_details: Option<JsonView<S>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost_details: Option<JsonView<S>>,
}

#[derive(Serialize)]
pub(super) struct ErrorOutput<'a, S: Serialize + AsRef<str>>(
    #[serde(with = "SerializeError")] pub &'a ResponseError<S>,
);

#[derive(Serialize)]
#[serde(remote = "ResponseError")]
struct SerializeError<S: Serialize + AsRef<str>> {
    code: u32,
    message: S,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<JsonView<S>>,
}

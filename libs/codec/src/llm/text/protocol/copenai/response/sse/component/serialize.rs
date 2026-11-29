use super::super::super::super::request::{CollectionWire, ReasoningDetailWire};
use crate::json::JsonView;
use crate::llm::text::component::*;
use crate::llm::text::protocol::copenai::response::wire::{ErrorOutput, UsageOutput};
use serde::{Serialize, Serializer};
use serde_with::{SerializeAs, serde_as};

pub(in crate::llm::text::protocol::copenai::response::sse) struct Chunk<'a, S>(
    pub &'a SSETextResponseComponent<S>,
);

impl<S: Serialize + AsRef<str>> Serialize for Chunk<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use serde::ser::SerializeStruct;
        let chunk = self.0;
        let metadata = chunk.metadata();
        if metadata.incomplete.is_some() {
            return Err(serde::ser::Error::custom(
                "unsupported response-level incomplete status",
            ));
        }
        let created = metadata
            .created
            .ok_or_else(|| serde::ser::Error::custom("missing created"))?;
        let mut wire = serializer.serialize_struct(
            "ChatCompletionChunk",
            5 + usize::from(metadata.provider.is_some())
                + usize::from(metadata.system_fingerprint.is_some())
                + usize::from(metadata.service_tier.is_some())
                + usize::from(chunk.usage().is_some())
                + usize::from(chunk.error().is_some()),
        )?;
        wire.serialize_field("id", &metadata.id)?;
        wire.serialize_field("object", "chat.completion.chunk")?;
        wire.serialize_field("created", &created)?;
        wire.serialize_field("model", &metadata.model)?;
        if let Some(value) = &metadata.provider {
            wire.serialize_field("provider", value)?;
        }
        if let Some(value) = &metadata.system_fingerprint {
            wire.serialize_field("system_fingerprint", value)?;
        }
        if let Some(value) = &metadata.service_tier {
            wire.serialize_field("service_tier", value)?;
        }
        if let Some(choices) = chunk.choices() {
            wire.serialize_field("choices", &Choices(choices))?;
        } else {
            wire.serialize_field("choices", &[(); 0])?;
        }
        if let Some(usage) = chunk.usage() {
            wire.serialize_field("usage", &UsageOutput(usage))?;
        }
        if let Some(error) = chunk.error() {
            wire.serialize_field("error", &ErrorOutput(error))?;
        }
        wire.end()
    }
}

type DeltaChoice<S> = ResponseChoice<TextDelta<S>, S>;

#[serde_as]
#[derive(Serialize)]
struct Choices<'a, S: Serialize + AsRef<str>>(
    #[serde_as(as = "CollectionWire<ChoiceWire<S>>")] &'a Collection<DeltaChoice<S>, S>,
);

#[derive(Serialize)]
#[serde(remote = "DeltaChoice")]
struct ChoiceWire<S: Serialize + AsRef<str>> {
    index: u32,
    #[serde(rename = "delta", with = "DeltaWire")]
    output: TextDelta<S>,
    finish_reason: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_finish_reason: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logprobs: Option<JsonView<S>>,
}

impl<S: Serialize + AsRef<str>> SerializeAs<ResponseChoice<TextDelta<S>, S>> for ChoiceWire<S> {
    fn serialize_as<T: Serializer>(
        value: &ResponseChoice<TextDelta<S>, S>,
        serializer: T,
    ) -> Result<T::Ok, T::Error> {
        if value.output.citation.is_some() {
            return Err(serde::ser::Error::custom("unsupported citation delta"));
        }
        Self::serialize(value, serializer)
    }
}

#[serde_as]
#[derive(Serialize)]
#[serde(remote = "TextDelta")]
struct DeltaWire<S: Serialize + AsRef<str>> {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "DeltaWire::<S>::role"
    )]
    role: Option<Role>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "DeltaWire::<S>::content"
    )]
    content: Option<Content<S>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<S>,
    #[serde_as(as = "Option<CollectionWire<ToolWire<S>>>")]
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Collection<ToolCallDelta<S>, S>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_content: Option<S>,
    #[serde_as(as = "Option<CollectionWire<ReasoningDetailWire<S>>>")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_details: Option<Collection<ReasoningDetail<S>, S>>,
}

impl<S: Serialize + AsRef<str>> DeltaWire<S> {
    fn role<T: Serializer>(role: &Option<Role>, serializer: T) -> Result<T::Ok, T::Error> {
        role.map(|value| match value {
            Role::System => "system",
            Role::Developer => "developer",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        })
        .serialize(serializer)
    }

    fn content<T: Serializer>(
        content: &Option<Content<S>>,
        serializer: T,
    ) -> Result<T::Ok, T::Error> {
        match content {
            None | Some(Content::Null) => serializer.serialize_none(),
            Some(Content::Text(value)) => value.serialize(serializer),
            _ => Err(serde::ser::Error::custom(
                "chat delta content must be text or null",
            )),
        }
    }
}

#[derive(Serialize)]
struct ToolWire<S> {
    index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<S>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    function: Option<FunctionWire<S>>,
}

#[derive(Serialize)]
struct FunctionWire<S> {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arguments: Option<S>,
}

impl<S: Serialize> SerializeAs<ToolCallDelta<S>> for ToolWire<S> {
    fn serialize_as<T: Serializer>(
        value: &ToolCallDelta<S>,
        serializer: T,
    ) -> Result<T::Ok, T::Error> {
        let function =
            (value.name.is_some() || value.arguments.is_some()).then_some(FunctionWire {
                name: value.name.as_ref(),
                arguments: value.arguments.as_ref(),
            });
        ToolWire {
            index: value.index,
            id: value.id.as_ref(),
            kind: value.kind.map(|ToolType::Function| "function"),
            function,
        }
        .serialize(serializer)
    }
}

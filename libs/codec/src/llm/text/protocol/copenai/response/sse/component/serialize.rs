use super::super::super::super::request::{CollectionWire, ReasoningDetailWire};
use crate::json::JsonView;
use crate::llm::text::component::*;
use crate::llm::text::protocol::copenai::response::wire::{ErrorOutput, UsageOutput};
use serde::{Serialize, Serializer};
use serde_with::{SerializeAs, serde_as};

pub(in crate::llm::text::protocol::copenai::response::sse) struct Chunk<'a, S>(
    pub &'a SSETextResponseComponent<S>,
    pub bool,
    pub u64,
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
        wire.serialize_field("created", &self.2)?;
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
            if self.1 && Self::has_grounding(choices) {
                wire.serialize_field("choices", &GroundedChoices(choices))?;
            } else {
                wire.serialize_field("choices", &Choices(choices))?;
            }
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

impl<S> Chunk<'_, S> {
    fn has_grounding(choices: &StreamChoices<S>) -> bool {
        let grounded =
            |choice: &DeltaChoice<S>| choice.output.gemini_grounding.grounding_metadata.is_some();
        match choices {
            Collection::Single(choice) => grounded(choice),
            Collection::Owned(choices) => choices.iter().any(grounded),
            Collection::View(_) => false,
        }
    }
}

struct GroundedChoices<'a, S>(&'a StreamChoices<S>);

impl<S: Serialize + AsRef<str>> Serialize for GroundedChoices<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use serde::ser::SerializeSeq;
        let choices = match self.0 {
            Collection::Single(choice) => std::slice::from_ref(choice),
            Collection::Owned(choices) => choices,
            Collection::View(_) => return Err(serde::ser::Error::custom("expected typed choices")),
        };
        let mut seq = serializer.serialize_seq(Some(choices.len()))?;
        for choice in choices {
            seq.serialize_element(&GroundedChoice(choice))?;
        }
        seq.end()
    }
}

struct GroundedChoice<'a, S>(&'a DeltaChoice<S>);

impl<S: Serialize + AsRef<str>> Serialize for GroundedChoice<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use super::super::super::grounding::{Annotation, Grounding};
        use serde::ser::SerializeMap;
        let choice = self.0;
        let delta = &choice.output;
        if delta.citation.is_some() {
            return Err(serde::ser::Error::custom("unsupported citation delta"));
        }
        let raw = &delta.gemini_grounding;
        let grounding = raw
            .grounding_metadata
            .as_ref()
            .filter(|_| delta.annotations.is_none())
            .and_then(|view| serde_json::from_str::<Grounding<'_>>(view.as_ref()).ok());
        let Some(grounding) = grounding else {
            return ChoiceWire::serialize(choice, serializer);
        };
        let annotations: Vec<_> = grounding
            .annotations(&delta.content, &raw.text_part_indices, true)
            .collect();
        if annotations.is_empty() {
            return ChoiceWire::serialize(choice, serializer);
        }
        #[derive(Serialize)]
        #[serde(bound(serialize = "S: Serialize + AsRef<str>"))]
        struct AnnotatedDelta<'a, S> {
            #[serde(flatten, with = "DeltaWire")]
            delta: &'a TextDelta<S>,
            annotations: &'a [Annotation<'a>],
        }
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("index", &choice.index)?;
        map.serialize_entry(
            "delta",
            &AnnotatedDelta {
                delta,
                annotations: &annotations,
            },
        )?;
        map.serialize_entry("finish_reason", &choice.finish_reason)?;
        if let Some(reason) = &choice.native_finish_reason {
            map.serialize_entry("native_finish_reason", reason)?;
        }
        if let Some(logprobs) = &choice.logprobs {
            map.serialize_entry("logprobs", logprobs)?;
        }
        map.end()
    }
}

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
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<JsonView<S>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotations: Option<JsonView<S>>,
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
            Some(content) => super::super::super::content::ChatText(content).serialize(serializer),
            None => serializer.serialize_none(),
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

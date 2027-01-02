use super::decoder::SseResponseDecodeError;
use crate::decoder::DecoderStatus;
use crate::json::JsonView;
use crate::llm::text::component::*;
use compallm_serde_rules::borrowed::Text;
use serde::Deserialize;
use serde_with::serde_as;

use super::super::wire::{ArrayWire, ErrorWire, RoleWire, UsageWire};

use super::super::super::request::ReasoningInput;

mod serialize;

pub(super) use serialize::Chunk;

#[serde_as]
#[derive(Deserialize)]
pub(super) struct ChoicesWire<'a>(
    #[serde(borrow)]
    #[serde_as(as = "ArrayWire<ChoiceWire<'a>>")]
    pub StreamChoices<&'a str>,
);

/// Usage and errors are boxed because few chunks have them.
#[serde_as]
#[derive(Deserialize)]
pub(super) struct ChunkWire<'a> {
    id: &'a str,
    created: u64,
    model: &'a str,
    #[serde(rename = "object")]
    _object: Option<ChunkObject>,
    #[serde(borrow)]
    provider: Option<Text<'a>>,
    #[serde(borrow)]
    system_fingerprint: Option<Text<'a>>,
    #[serde(borrow)]
    service_tier: Option<Text<'a>>,
    #[serde(borrow, default)]
    #[serde_as(as = "Option<ArrayWire<ChoiceWire<'a>>>")]
    choices: Option<Collection<ResponseChoice<TextDelta<&'a str>, &'a str>, &'a str>>,
    #[serde(borrow)]
    usage: Option<Box<UsageWire<'a>>>,
    #[serde(borrow)]
    error: Option<Box<ErrorWire<'a>>>,
}

#[derive(Deserialize)]
enum ChunkObject {
    #[serde(rename = "chat.completion.chunk")]
    Chunk,
}

impl<'a> ChunkWire<'a> {
    pub(super) fn component(
        self,
    ) -> Result<DecoderStatus<SSETextResponseComponent<&'a str>>, SseResponseDecodeError> {
        let wire = self;
        let choices = match wire.choices {
            Some(choices) => choices,
            None if wire.error.is_some() => Collection::Owned(Vec::new()),
            None => return Err(SseResponseDecodeError::InvalidChunk("missing choices")),
        };
        Ok(DecoderStatus::Component(
            SSETextResponseComponent::from_chunk(
                ResponseMetadata {
                    incomplete: None,
                    id: wire.id,
                    created: Some(wire.created),
                    model: wire.model,
                    provider: wire.provider.map(|Text(value)| value),
                    system_fingerprint: wire.system_fingerprint.map(|Text(value)| value),
                    service_tier: wire.service_tier.map(|Text(value)| value),
                },
                choices,
                wire.usage.map(|usage| (*usage).into()),
                wire.error.map(|error| (*error).into()),
            ),
        ))
    }
}

#[derive(Deserialize)]
struct ChoiceWire<'a> {
    index: u32,
    #[serde(borrow)]
    delta: DeltaWire<'a>,
    #[serde(borrow)]
    finish_reason: Option<Text<'a>>,
    #[serde(borrow)]
    native_finish_reason: Option<Text<'a>>,
    #[serde(borrow)]
    logprobs: Option<JsonView<&'a str>>,
}

impl<'a> From<ChoiceWire<'a>> for ResponseChoice<TextDelta<&'a str>, &'a str> {
    fn from(wire: ChoiceWire<'a>) -> Self {
        Self {
            index: wire.index,
            output: wire.delta.into(),
            finish_reason: wire.finish_reason.map(|Text(value)| value),
            native_finish_reason: wire.native_finish_reason.map(|Text(value)| value),
            logprobs: wire.logprobs,
        }
    }
}

#[serde_as]
#[derive(Deserialize)]
struct DeltaWire<'a> {
    role: Option<RoleWire>,
    #[serde(
        default,
        borrow,
        deserialize_with = "compallm_serde_rules::borrowed::present_optional_text"
    )]
    content: Option<Option<&'a str>>,
    #[serde(borrow)]
    audio: Option<crate::json::JsonObjectView<'a>>,
    #[serde(borrow)]
    annotations: Option<crate::json::JsonArrayView<'a>>,
    #[serde(borrow)]
    refusal: Option<Text<'a>>,
    #[serde(borrow, default)]
    #[serde_as(as = "Option<ArrayWire<ToolCallWire<'a>>>")]
    tool_calls: Option<Collection<ToolCallDelta<&'a str>, &'a str>>,
    #[serde(borrow)]
    reasoning: Option<Text<'a>>,
    #[serde(borrow)]
    reasoning_content: Option<Text<'a>>,
    #[serde(borrow, default)]
    #[serde_as(as = "Option<ArrayWire<ReasoningInput<'a>>>")]
    reasoning_details: Option<Collection<ReasoningDetail<&'a str>, &'a str>>,
}

impl<'a> From<DeltaWire<'a>> for TextDelta<&'a str> {
    fn from(wire: DeltaWire<'a>) -> Self {
        Self {
            content_index: None,
            citation: None,
            hosted_tool_block: None,
            gemini_grounding: None,
            role: wire.role.map(Into::into),
            content: wire
                .content
                .map(|value| value.map_or(Content::Null, Content::Text)),
            audio: wire.audio.map(|value| value.0),
            annotations: wire.annotations.map(|value| value.0),
            refusal: wire.refusal.map(|Text(value)| value),
            tool_calls: wire.tool_calls,
            reasoning: wire.reasoning.map(|Text(value)| value),
            reasoning_content: wire.reasoning_content.map(|Text(value)| value),
            reasoning_details: wire.reasoning_details,
        }
    }
}

#[derive(Deserialize)]
struct ToolCallWire<'a> {
    index: u32,
    #[serde(borrow)]
    id: Option<Text<'a>>,
    #[serde(rename = "type")]
    kind: Option<ToolKind>,
    #[serde(borrow)]
    function: Option<FunctionWire<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ToolKind {
    Function,
}

#[derive(Default, Deserialize)]
struct FunctionWire<'a> {
    #[serde(borrow)]
    name: Option<Text<'a>>,
    #[serde(borrow)]
    arguments: Option<Text<'a>>,
}

impl<'a> From<ToolCallWire<'a>> for ToolCallDelta<&'a str> {
    fn from(wire: ToolCallWire<'a>) -> Self {
        let function = wire.function.unwrap_or_default();
        Self {
            index: wire.index,
            id: wire.id.map(|Text(value)| value),
            kind: wire.kind.map(|ToolKind::Function| ToolType::Function),
            name: function.name.map(|Text(value)| value),
            arguments: function.arguments.map(|Text(value)| value),
        }
    }
}

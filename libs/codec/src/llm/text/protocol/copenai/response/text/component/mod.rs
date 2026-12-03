use crate::json::JsonView;
use crate::llm::text::component::{
    Collection, Content, Message, ReasoningDetail, ResponseChoice, ResponseMessage, ToolCall,
};
use compallm_serde_rules::borrowed::{self, Text};
use serde::Deserialize;
use serde_with::serde_as;

use super::super::super::request::{ReasoningInput, ToolCallInput};
use super::super::wire::{ArrayWire, RoleWire};

mod serialize;

pub(super) use serialize::ChoiceOutput;

#[derive(Deserialize)]
pub(super) struct ChoiceWire<'a> {
    index: u32,
    #[serde(borrow)]
    message: MessageWire<'a>,
    #[serde(borrow)]
    finish_reason: Option<Text<'a>>,
    #[serde(borrow)]
    native_finish_reason: Option<Text<'a>>,
    #[serde(borrow)]
    logprobs: Option<JsonView<&'a str>>,
}

impl<'a> From<ChoiceWire<'a>> for ResponseChoice<ResponseMessage<&'a str>, &'a str> {
    fn from(wire: ChoiceWire<'a>) -> Self {
        Self {
            index: wire.index,
            output: wire.message.into(),
            finish_reason: wire.finish_reason.map(|Text(value)| value),
            native_finish_reason: wire.native_finish_reason.map(|Text(value)| value),
            logprobs: wire.logprobs,
        }
    }
}

#[serde_as]
#[derive(Deserialize)]
struct MessageWire<'a> {
    role: RoleWire,
    #[serde(default, borrow, deserialize_with = "borrowed::present_optional_text")]
    content: Option<Option<&'a str>>,
    #[serde(borrow)]
    refusal: Option<Text<'a>>,
    #[serde(borrow, default, deserialize_with = "annotations")]
    annotations: Option<JsonView<&'a str>>,
    #[serde(default, borrow)]
    #[serde_as(as = "Option<ArrayWire<ToolCallInput<'a>>>")]
    tool_calls: Option<Collection<ToolCall<&'a str>, &'a str>>,
    #[serde(borrow)]
    reasoning: Option<Text<'a>>,
    #[serde(borrow)]
    reasoning_content: Option<Text<'a>>,
    #[serde(default, borrow)]
    #[serde_as(as = "Option<ArrayWire<ReasoningInput<'a>>>")]
    reasoning_details: Option<Collection<ReasoningDetail<&'a str>, &'a str>>,
}

impl<'a> From<MessageWire<'a>> for ResponseMessage<&'a str> {
    fn from(wire: MessageWire<'a>) -> Self {
        Self {
            id: None,
            incomplete: false,
            message: Message {
                role: wire.role.into(),
                content: wire
                    .content
                    .map(|value| value.map_or(Content::Null, Content::Text)),
                tool_calls: wire.tool_calls,
                tool_call_id: None,
                reasoning: wire.reasoning.map(|Text(value)| value),
                reasoning_content: wire.reasoning_content.map(|Text(value)| value),
                reasoning_details: wire.reasoning_details,
            },
            refusal: wire.refusal.map(|Text(value)| value),
            annotations: wire.annotations,
            gemini_grounding: Default::default(),
        }
    }
}

fn annotations<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<JsonView<&'de str>>, D::Error> {
    JsonView::deserialize_array(de).map(Some)
}

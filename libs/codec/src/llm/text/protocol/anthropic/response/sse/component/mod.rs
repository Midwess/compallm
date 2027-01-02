use super::super::wire::{Error, Usage};
use compallm_serde_rules::borrowed::Text;
use serde::Deserialize;

mod serialize;

pub(super) use serialize::EventOutput;

/// One stream event. Most are deltas, so the parts that start a message or block are boxed.
#[derive(Deserialize)]
pub(super) struct Event<'a> {
    #[serde(rename = "type")]
    pub kind: &'a str,
    pub index: Option<u32>,
    #[serde(borrow)]
    pub message: Option<Box<Message<'a>>>,
    #[serde(borrow)]
    pub content_block: Option<Box<Block<'a>>>,
    #[serde(skip)]
    pub block_source: Option<crate::json::JsonView<&'a str>>,
    #[serde(borrow)]
    pub delta: Option<Delta<'a>>,
    pub usage: Option<Usage>,
    #[serde(borrow)]
    pub error: Option<Error<'a>>,
}

#[derive(Deserialize)]
pub(super) struct Message<'a> {
    pub id: &'a str,
    pub model: &'a str,
    pub role: &'a str,
    #[serde(rename = "type")]
    pub kind: &'a str,
    #[serde(rename = "content")]
    pub _content: [(); 0],
    pub usage: Option<Usage>,
}

#[derive(Deserialize)]
pub(super) struct Block<'a> {
    #[serde(rename = "type")]
    pub kind: &'a str,
    #[serde(borrow)]
    pub text: Option<Text<'a>>,
    #[serde(borrow)]
    pub citations: Option<crate::json::JsonArrayView<'a>>,
    #[serde(borrow)]
    pub id: Option<Text<'a>>,
    #[serde(borrow)]
    pub name: Option<Text<'a>>,
    #[serde(borrow)]
    pub input: Option<crate::json::JsonObjectView<'a>>,
    #[serde(borrow)]
    pub thinking: Option<Text<'a>>,
    #[serde(borrow)]
    pub signature: Option<Text<'a>>,
    #[serde(borrow)]
    pub data: Option<Text<'a>>,
}

#[derive(Deserialize)]
pub(super) struct Delta<'a> {
    #[serde(rename = "type", borrow)]
    pub kind: Option<Text<'a>>,
    #[serde(borrow)]
    pub text: Option<Text<'a>>,
    #[serde(borrow)]
    pub citation: Option<crate::json::JsonObjectView<'a>>,
    #[serde(borrow)]
    pub partial_json: Option<Text<'a>>,
    #[serde(borrow)]
    pub thinking: Option<Text<'a>>,
    #[serde(borrow)]
    pub signature: Option<Text<'a>>,
    #[serde(borrow)]
    pub stop_reason: Option<Text<'a>>,
}

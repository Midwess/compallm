use super::super::text::component::{ErrorWire, UsageWire};
use compallm_serde_rules::borrowed::Text;
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Event<'a> {
    #[serde(rename = "type")]
    pub kind: &'a str,
    pub output_index: Option<u32>,
    pub content_index: Option<u32>,
    pub annotation_index: Option<u32>,
    #[serde(borrow)]
    pub annotation: Option<crate::json::JsonObjectView<'a>>,
    pub summary_index: Option<u32>,
    #[serde(borrow)]
    pub item_id: Option<Text<'a>>,
    #[serde(borrow)]
    pub delta: Option<Text<'a>>,
    #[serde(borrow)]
    pub logprobs: Option<crate::json::JsonArrayView<'a>>,
    #[serde(borrow)]
    pub response: Option<Response<'a>>,
    #[serde(borrow)]
    pub item: Option<Item<'a>>,
    #[serde(borrow)]
    pub message: Option<Text<'a>>,
}

#[derive(Deserialize)]
pub(super) struct Item<'a> {
    #[serde(rename = "type")]
    pub kind: &'a str,
    #[serde(borrow)]
    pub id: Option<Text<'a>>,
    #[serde(borrow)]
    pub call_id: Option<Text<'a>>,
    #[serde(borrow)]
    pub name: Option<Text<'a>>,
    #[serde(borrow)]
    pub arguments: Option<Text<'a>>,
    #[serde(borrow)]
    pub encrypted_content: Option<Text<'a>>,
}

#[derive(Deserialize)]
pub(super) struct Response<'a> {
    pub id: &'a str,
    pub model: &'a str,
    pub created_at: u64,
    pub status: &'a str,
    #[serde(borrow)]
    pub incomplete_details: Option<super::super::status::IncompleteWire<'a>>,
    #[serde(borrow)]
    pub usage: Option<UsageWire<'a>>,
    #[serde(borrow)]
    pub error: Option<ErrorWire<'a>>,
}

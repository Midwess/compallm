use crate::json::JsonView;
use crate::llm::text::component::{Message, ResponseChoice, ResponseMessage};
use crate::llm::text::protocol::copenai::request::MessageWire;
use serde::Serialize;

type Choice<S> = ResponseChoice<ResponseMessage<S>, S>;

#[derive(Serialize)]
pub(in crate::llm::text::protocol::copenai::response::text) struct ChoiceOutput<
    'a,
    S: Serialize + AsRef<str>,
>(#[serde(with = "ChoiceWire")] pub &'a Choice<S>);

#[derive(Serialize)]
#[serde(remote = "Choice")]
struct ChoiceWire<S: Serialize + AsRef<str>> {
    index: u32,
    #[serde(rename = "message", with = "ResponseMessageWire")]
    output: ResponseMessage<S>,
    finish_reason: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_finish_reason: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logprobs: Option<JsonView<S>>,
}

#[derive(Serialize)]
#[serde(remote = "ResponseMessage")]
struct ResponseMessageWire<S: Serialize + AsRef<str>> {
    #[serde(flatten, with = "MessageWire")]
    message: Message<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<S>,
}

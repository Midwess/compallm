use crate::json::JsonView;
use crate::llm::text::component::{Message, ResponseChoice, ResponseMessage};
use crate::llm::text::protocol::copenai::request::MessageWire;
use serde::Serialize;

type Choice<S> = ResponseChoice<ResponseMessage<S>, S>;

#[derive(Serialize)]
#[serde(bound(serialize = "S: Serialize + AsRef<str>"))]
pub(in crate::llm::text::protocol::copenai::response::text) struct ChoiceOutput<'a, S> {
    index: u32,
    #[serde(rename = "message", with = "ResponseMessageWire")]
    output: &'a ResponseMessage<S>,
    finish_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_finish_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logprobs: Option<&'a JsonView<S>>,
}

impl<'a, S: Serialize + AsRef<str>> ChoiceOutput<'a, S> {
    pub(in crate::llm::text::protocol::copenai::response::text) fn new(
        choice: &'a Choice<S>,
        finish: Option<&'a str>,
        native: Option<&'a str>,
    ) -> Self {
        Self {
            index: choice.index,
            output: &choice.output,
            finish_reason: finish.or_else(|| choice.finish_reason.as_ref().map(AsRef::as_ref)),
            native_finish_reason: native
                .or_else(|| choice.native_finish_reason.as_ref().map(AsRef::as_ref)),
            logprobs: choice.logprobs.as_ref(),
        }
    }
}
#[derive(Serialize)]
#[serde(remote = "ResponseMessage")]
struct ResponseMessageWire<S: Serialize + AsRef<str>> {
    #[serde(flatten, with = "MessageWire")]
    message: Message<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<S>,
}

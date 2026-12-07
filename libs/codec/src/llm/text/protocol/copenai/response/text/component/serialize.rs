use super::super::super::grounding::Grounding;
use crate::json::JsonView;
use crate::llm::text::component::{Message, ResponseChoice, ResponseMessage};
use crate::llm::text::protocol::copenai::request::MessageWire;
use serde::{Serialize, Serializer};

type Choice<S> = ResponseChoice<ResponseMessage<S>, S>;

#[derive(Serialize)]
#[serde(bound(serialize = "S: Serialize + AsRef<str>"))]
pub(in crate::llm::text::protocol::copenai::response::text) struct ChoiceOutput<'a, S> {
    index: u32,
    #[serde(
        rename = "message",
        serialize_with = "ChoiceOutput::<S>::serialize_message"
    )]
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
    #[serde(flatten, serialize_with = "MessageWire::serialize_response")]
    message: Message<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<S>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<JsonView<S>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotations: Option<JsonView<S>>,
}

impl<S: Serialize + AsRef<str>> ChoiceOutput<'_, S> {
    fn serialize_message<T: Serializer>(
        value: &&ResponseMessage<S>,
        serializer: T,
    ) -> Result<T::Ok, T::Error> {
        let Some(grounding) = value.gemini_grounding.grounding_metadata.as_ref() else {
            return ResponseMessageWire::serialize(value, serializer);
        };
        if value.annotations.is_some() {
            return ResponseMessageWire::serialize(value, serializer);
        }
        let Ok(grounding) = serde_json::from_str::<Grounding<'_>>(grounding.as_ref()) else {
            return ResponseMessageWire::serialize(value, serializer);
        };
        let annotations: Vec<_> = grounding
            .annotations(
                &value.message.content,
                &value.gemini_grounding.text_part_indices,
                false,
            )
            .collect();
        if annotations.is_empty() {
            return ResponseMessageWire::serialize(value, serializer);
        }
        #[derive(Serialize)]
        #[serde(bound(serialize = "S: Serialize + AsRef<str>"))]
        struct AnnotatedMessage<'a, S: Serialize + AsRef<str>> {
            #[serde(flatten, with = "ResponseMessageWire")]
            message: &'a ResponseMessage<S>,
            annotations: &'a [super::super::super::grounding::Annotation<'a>],
        }
        AnnotatedMessage {
            message: value,
            annotations: &annotations,
        }
        .serialize(serializer)
    }
}

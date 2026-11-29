use crate::json::JsonView;
use crate::llm::text::component::{
    ResponseError, ResponseMessage, ResponseMetadata, ResponseUsage,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputPart<S> {
    Text(S),
    Refusal(S),
    AnnotatedText {
        text: S,
        annotations: JsonView<S>,
    },
    ScoredText {
        text: S,
        annotations: Option<JsonView<S>>,
        logprobs: JsonView<S>,
    },
}

pub enum OpenAIResponseSseEvent<'a, S = String> {
    Created(&'a ResponseMetadata<S>),
    ItemAdded {
        output_index: u32,
        item_id: &'a str,
    },
    FunctionAdded {
        output_index: u32,
        item_id: &'a str,
        call_id: &'a str,
        name: &'a str,
    },
    FunctionDelta {
        output_index: u32,
        arguments: &'a str,
    },
    FunctionDone {
        output_index: u32,
        arguments: &'a str,
    },
    ReasoningAdded {
        output_index: u32,
        item_id: &'a str,
    },
    SummaryAdded {
        output_index: u32,
        summary_index: u32,
    },
    SummaryDelta {
        output_index: u32,
        summary_index: u32,
        text: &'a str,
    },
    SummaryDone {
        output_index: u32,
        summary_index: u32,
        text: &'a str,
    },
    PartAdded {
        output_index: u32,
        content_index: u32,
        part: OutputPart<&'a str>,
    },
    Delta {
        output_index: u32,
        content_index: u32,
        part: OutputPart<&'a str>,
    },
    AnnotationAdded {
        output_index: u32,
        content_index: u32,
        annotation_index: u32,
        annotation: JsonView<&'a str>,
    },
    PartDone {
        output_index: u32,
        content_index: u32,
        part: OutputPart<&'a str>,
    },
    ItemDone {
        output_index: u32,
        item: &'a ResponseMessage<S>,
    },
    Completed {
        metadata: &'a ResponseMetadata<S>,
        output: &'a [ResponseMessage<S>],
        usage: Option<&'a ResponseUsage<S>>,
    },
    Incomplete {
        metadata: &'a ResponseMetadata<S>,
        output: &'a [ResponseMessage<S>],
        usage: Option<&'a ResponseUsage<S>>,
    },
    Error(&'a ResponseError<S>),
}

impl OutputPart<&str> {
    pub(super) fn kind(&self) -> bool {
        matches!(self, Self::Refusal(_))
    }
}

use crate::json::JsonView;
use crate::llm::text::component::{
    ResponseError, ResponseMessage, ResponseMetadata, ResponseUsage,
};

pub(in super::super) enum OutputPart<S> {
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

/// An event of the Responses stream. Each message item holds one content part.
pub(in super::super) enum Event<'a> {
    Created(&'a ResponseMetadata),
    InProgress(&'a ResponseMetadata),
    ItemAdded {
        output_index: u32,
    },
    FunctionAdded {
        output_index: u32,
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
        part: OutputPart<&'a str>,
    },
    Delta {
        output_index: u32,
        part: OutputPart<&'a str>,
    },
    AnnotationAdded {
        output_index: u32,
        annotation_index: u32,
        annotation: JsonView<&'a str>,
    },
    PartDone {
        output_index: u32,
        part: OutputPart<&'a str>,
    },
    ItemDone {
        output_index: u32,
        item: &'a ResponseMessage,
    },
    /// Ends the response. The metadata says whether it is incomplete.
    Ended {
        metadata: &'a ResponseMetadata,
        output: &'a [ResponseMessage],
        usage: Option<&'a ResponseUsage>,
    },
    Error(&'a ResponseError<&'a str>),
}

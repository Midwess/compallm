use crate::llm::text::component::{
    ResponseError, ResponseMessage, ResponseMetadata, ResponseUsage,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputPart<S> {
    Text(S),
    Refusal(S),
}

pub enum OpenAIResponseSseEvent<'a, S = String> {
    Created(&'a ResponseMetadata<S>),
    ItemAdded {
        output_index: u32,
        item_id: &'a str,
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
    Error(&'a ResponseError<S>),
}

impl OutputPart<&str> {
    pub(super) fn kind(self) -> bool {
        matches!(self, Self::Refusal(_))
    }
}

use super::projection::CompletionProjection;
use crate::llm::text::response::sse::{
    decoder::SseFrameError,
    json::{
        EventJson,
        Rule::{self, Object, Value},
    },
};

const RULES: &[Rule] = &[
    Value("type"),
    Value("output_index"),
    Value("content_index"),
    Value("annotation_index"),
    Value("annotation"),
    Value("summary_index"),
    Value("item_id"),
    Value("delta"),
    Value("logprobs"),
    Value("message"),
    Object(
        "response",
        &[
            Value("id"),
            Value("model"),
            Value("created_at"),
            Value("status"),
            Value("incomplete_details"),
            Value("usage"),
            Value("error"),
        ],
    ),
    Object(
        "item",
        &[
            Value("type"),
            Value("id"),
            Value("call_id"),
            Value("name"),
            Value("arguments"),
            Value("encrypted_content"),
        ],
    ),
];

pub(super) struct StreamedParser {
    projection: CompletionProjection,
    pub json: EventJson,
}

impl Default for StreamedParser {
    fn default() -> Self {
        Self {
            projection: CompletionProjection::default(),
            json: EventJson::new(RULES),
        }
    }
}

impl StreamedParser {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<(), SseFrameError> {
        self.projection
            .push(bytes, |bytes| Ok(self.json.push(bytes)?))
    }

    pub(super) fn seal(&mut self) -> Result<(), SseFrameError> {
        self.projection.finish()?;
        self.projection = CompletionProjection::default();
        Ok(self.json.seal()?)
    }
}

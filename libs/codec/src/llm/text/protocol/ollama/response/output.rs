use crate::encoder::EncoderError;
use crate::json::JsonView;
use crate::llm::text::component::{ReasoningDetail, ResponseTiming, ResponseUsage};
use crate::llm::text::response::Finish;
use serde::Serialize;
use std::borrow::Cow;

/// A whole reply, or one record of a streamed reply.
#[derive(Serialize)]
pub(super) struct Record<'a> {
    pub(super) model: &'a str,
    pub(super) message: &'a MessageOutput,
    pub(super) done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) done_reason: Option<&'a str>,
    #[serde(flatten)]
    pub(super) counts: Option<Counts>,
}

#[derive(Serialize)]
pub(super) struct ErrorRecord<'a> {
    pub(super) error: &'a str,
}

#[derive(Serialize)]
pub(super) struct MessageOutput {
    role: &'static str,
    pub(super) content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) tool_calls: Vec<CallOutput>,
}

#[derive(Serialize)]
pub(super) struct CallOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    function: FunctionOutput,
}

#[derive(Serialize)]
struct FunctionOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<u32>,
    name: String,
    arguments: JsonView,
}

#[derive(Serialize)]
pub(super) struct Counts {
    prompt_eval_count: u64,
    eval_count: u64,
    #[serde(flatten, with = "TimingWire")]
    timing: ResponseTiming,
}

#[derive(Serialize)]
#[serde(remote = "ResponseTiming")]
struct TimingWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    total_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    load_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_eval_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eval_duration: Option<u64>,
}

impl<S> From<&ResponseUsage<S>> for Counts {
    fn from(usage: &ResponseUsage<S>) -> Self {
        Self {
            prompt_eval_count: usage.prompt_tokens,
            eval_count: usage.completion_tokens,
            timing: usage.timing.as_deref().copied().unwrap_or_default(),
        }
    }
}

impl MessageOutput {
    /// Ollama has no field for refusals, so their text joins the content.
    pub(super) fn new(
        text: &str,
        refusal: &str,
        reasoning: &[ReasoningDetail<Cow<'_, str>>],
    ) -> Self {
        let thinking: String = reasoning.iter().filter_map(ReasoningDetail::text).collect();
        Self {
            role: "assistant",
            content: [text, refusal].concat(),
            thinking: Some(thinking).filter(|thinking| !thinking.is_empty()),
            tool_calls: Vec::new(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.content.is_empty() && self.thinking.is_none() && self.tool_calls.is_empty()
    }
}

impl CallOutput {
    pub(super) fn new(
        index: Option<u32>,
        id: Option<&str>,
        name: &str,
        arguments: &str,
    ) -> Result<Self, EncoderError> {
        if name.is_empty() {
            return Err(EncoderError::InvalidInput("tool call without a name"));
        }
        Ok(Self {
            id: id.map(str::to_owned),
            function: FunctionOutput {
                index,
                name: name.to_owned(),
                arguments: JsonView::from_validated(arguments.to_owned()),
            },
        })
    }
}

/// Returns the done reason. Ollama does not report tool calls as one.
pub(super) fn done_reason(finish: Finish, native: Option<&str>) -> &'static str {
    match (finish, native) {
        (Finish::Stop, Some("load")) => "load",
        (Finish::Stop, Some("unload")) => "unload",
        (Finish::Stop | Finish::ToolCalls, _) => "stop",
        (finish, _) => finish.name(),
    }
}

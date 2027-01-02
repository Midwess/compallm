use super::super::serialize::{
    Annotations, ErrorOutput, FunctionOutput, Part, ResponseItemOutput, Summary, UsageOutput,
};
use super::super::status::IncompleteOutput;
use super::event::{Event, OutputPart};
use crate::llm::text::component::{ResponseMessage, ResponseMetadata};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};

pub(in super::super) struct Wire<'a, 'event> {
    pub event: &'a Event<'event>,
    pub sequence: u64,
    pub item_id: &'a str,
    pub function_name: &'a str,
    pub value_done: bool,
}

impl Wire<'_, '_> {
    pub fn name(&self) -> &'static str {
        use Event as E;
        match self.event {
            E::Created(_) => "response.created",
            E::InProgress(_) => "response.in_progress",
            E::ItemAdded { .. } | E::FunctionAdded { .. } | E::ReasoningAdded { .. } => {
                "response.output_item.added"
            }
            E::FunctionDelta { .. } => "response.function_call_arguments.delta",
            E::FunctionDone { .. } => "response.function_call_arguments.done",
            E::SummaryAdded { .. } => "response.reasoning_summary_part.added",
            E::SummaryDelta { .. } => "response.reasoning_summary_text.delta",
            E::SummaryDone { .. } if self.value_done => "response.reasoning_summary_text.done",
            E::SummaryDone { .. } => "response.reasoning_summary_part.done",
            E::PartAdded { .. } => "response.content_part.added",
            E::Delta {
                part:
                    OutputPart::Text(_)
                    | OutputPart::AnnotatedText { .. }
                    | OutputPart::ScoredText { .. },
                ..
            } => "response.output_text.delta",
            E::Delta {
                part: OutputPart::Refusal(_),
                ..
            } => "response.refusal.delta",
            E::PartDone {
                part:
                    OutputPart::Text(_)
                    | OutputPart::AnnotatedText { .. }
                    | OutputPart::ScoredText { .. },
                ..
            } if self.value_done => "response.output_text.done",
            E::PartDone {
                part: OutputPart::Refusal(_),
                ..
            } if self.value_done => "response.refusal.done",
            E::PartDone { .. } => "response.content_part.done",
            E::AnnotationAdded { .. } => "response.output_text.annotation.added",
            E::ItemDone { .. } => "response.output_item.done",
            E::Ended { metadata, .. } if metadata.incomplete.is_some() => "response.incomplete",
            E::Ended { .. } => "response.completed",
            E::Error(_) => "error",
        }
    }
}

impl Serialize for Wire<'_, '_> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use Event as E;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("type", self.name())?;
        map.serialize_entry("sequence_number", &self.sequence)?;
        match self.event {
            E::Created(metadata) | E::InProgress(metadata) => map.serialize_entry(
                "response",
                &Snapshot {
                    metadata,
                    status: "in_progress",
                    output: Items(&[]),
                    usage: None,
                },
            )?,
            E::Ended {
                metadata,
                output,
                usage,
            } => map.serialize_entry(
                "response",
                &Snapshot {
                    metadata,
                    status: if metadata.incomplete.is_some() {
                        "incomplete"
                    } else {
                        "completed"
                    },
                    output: Items(output),
                    usage: usage.map(UsageOutput::from),
                },
            )?,
            E::ItemAdded { output_index } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry(
                    "item",
                    &NewItem {
                        kind: "message",
                        id: self.item_id,
                        role: "assistant",
                        status: "in_progress",
                        content: [],
                    },
                )?;
            }
            E::ItemDone { output_index, item } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry(
                    "item",
                    &ResponseItemOutput::try_from(*item).map_err(serde::ser::Error::custom)?,
                )?;
            }
            E::FunctionAdded {
                output_index,
                call_id,
                name,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry(
                    "item",
                    &FunctionOutput::started(self.item_id, call_id, name),
                )?;
            }
            E::ReasoningAdded { output_index } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry(
                    "item",
                    &NewReasoning {
                        kind: "reasoning",
                        id: self.item_id,
                        summary: [],
                    },
                )?;
            }
            E::FunctionDelta {
                output_index,
                arguments,
            }
            | E::FunctionDone {
                output_index,
                arguments,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry("item_id", self.item_id)?;
                if matches!(self.event, E::FunctionDone { .. }) {
                    map.serialize_entry("name", self.function_name)?;
                    map.serialize_entry("arguments", arguments)?;
                } else {
                    map.serialize_entry("delta", arguments)?;
                }
            }
            E::SummaryAdded {
                output_index,
                summary_index,
            }
            | E::SummaryDelta {
                output_index,
                summary_index,
                ..
            }
            | E::SummaryDone {
                output_index,
                summary_index,
                ..
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry("summary_index", summary_index)?;
                map.serialize_entry("item_id", self.item_id)?;
                match self.event {
                    E::SummaryAdded { .. } => map.serialize_entry("part", &Summary::from(""))?,
                    E::SummaryDelta { text, .. } => map.serialize_entry("delta", text)?,
                    E::SummaryDone { text, .. } if self.value_done => {
                        map.serialize_entry("text", text)?
                    }
                    E::SummaryDone { text, .. } => {
                        map.serialize_entry("part", &Summary::from(*text))?
                    }
                    _ => unreachable!(),
                }
            }
            E::PartAdded { output_index, part }
            | E::PartDone { output_index, part }
            | E::Delta { output_index, part } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry("content_index", &0)?;
                map.serialize_entry("item_id", self.item_id)?;
                if matches!(self.event, E::Delta { .. }) {
                    let (OutputPart::Text(text)
                    | OutputPart::Refusal(text)
                    | OutputPart::AnnotatedText { text, .. }
                    | OutputPart::ScoredText { text, .. }) = part;
                    map.serialize_entry("delta", text)?;
                    match part {
                        OutputPart::Text(_) => map.serialize_entry("logprobs", &[(); 0])?,
                        OutputPart::ScoredText { logprobs, .. } => {
                            map.serialize_entry("logprobs", logprobs)?
                        }
                        _ => {}
                    }
                } else if self.value_done {
                    match part {
                        OutputPart::Text(text) | OutputPart::AnnotatedText { text, .. } => {
                            map.serialize_entry("text", text)?;
                            map.serialize_entry("logprobs", &[(); 0])?;
                        }
                        OutputPart::Refusal(refusal) => map.serialize_entry("refusal", refusal)?,
                        OutputPart::ScoredText { text, logprobs, .. } => {
                            map.serialize_entry("text", text)?;
                            map.serialize_entry("logprobs", logprobs)?;
                        }
                    }
                } else {
                    let part = match part {
                        OutputPart::Text(text) => Part::text(text),
                        OutputPart::AnnotatedText { text, annotations } => Part::annotated(
                            text,
                            Annotations::try_from(annotations.borrowed())
                                .map_err(serde::ser::Error::custom)?,
                        ),
                        OutputPart::Refusal(refusal) => Part::Refusal { refusal },
                        OutputPart::ScoredText {
                            text,
                            annotations,
                            logprobs,
                        } => Part::scored(
                            text,
                            annotations
                                .as_ref()
                                .map(|value| Annotations::try_from(value.borrowed()))
                                .transpose()
                                .map_err(serde::ser::Error::custom)?
                                .unwrap_or(Annotations::Empty([])),
                            Annotations::try_from(logprobs.borrowed())
                                .map_err(serde::ser::Error::custom)?,
                        ),
                    };
                    map.serialize_entry("part", &part)?;
                }
            }
            E::AnnotationAdded {
                output_index,
                annotation_index,
                annotation,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry("content_index", &0)?;
                map.serialize_entry("annotation_index", annotation_index)?;
                map.serialize_entry("item_id", self.item_id)?;
                map.serialize_entry("annotation", annotation)?;
            }
            E::Error(error) => {
                let value = ErrorOutput::from(*error);
                map.serialize_entry("code", &value.code)?;
                map.serialize_entry("message", &value.message)?;
                map.serialize_entry("param", &Option::<&str>::None)?;
            }
        }
        map.end()
    }
}

#[derive(Serialize)]
struct NewItem<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    role: &'static str,
    status: &'static str,
    content: [(); 0],
}

#[derive(Serialize)]
struct NewReasoning<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    summary: [(); 0],
}

struct Items<'a>(&'a [ResponseMessage]);

impl Serialize for Items<'_> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for item in self.0 {
            seq.serialize_element(
                &ResponseItemOutput::try_from(item).map_err(serde::ser::Error::custom)?,
            )?;
        }
        seq.end()
    }
}

struct Snapshot<'a> {
    metadata: &'a ResponseMetadata,
    status: &'static str,
    output: Items<'a>,
    usage: Option<UsageOutput<'a, String>>,
}

impl Serialize for Snapshot<'_> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("object", "response")?;
        map.serialize_entry("id", &self.metadata.id)?;
        map.serialize_entry("model", &self.metadata.model)?;
        map.serialize_entry("created_at", &self.metadata.created)?;
        map.serialize_entry("status", self.status)?;
        if self.status == "incomplete" {
            map.serialize_entry(
                "incomplete_details",
                &self
                    .metadata
                    .incomplete
                    .as_ref()
                    .map(IncompleteOutput::from),
            )?;
        }
        map.serialize_entry("output", &self.output)?;
        map.serialize_entry("usage", &self.usage)?;
        map.serialize_entry("error", &Option::<&str>::None)?;
        map.end()
    }
}

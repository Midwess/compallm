use super::super::serialize::{
    Annotations, ErrorOutput, FunctionOutput, Part, ResponseItemOutput, Summary, UsageOutput,
};
use super::super::status::IncompleteOutput;
use super::{OpenAIResponseSseEvent, OutputPart};
use crate::llm::text::component::{ResponseMessage, ResponseMetadata};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};

pub(super) struct Wire<'a, 'event, S> {
    pub event: &'a OpenAIResponseSseEvent<'event, S>,
    pub sequence: u64,
    pub item_id: &'a str,
    pub function_name: &'a str,
    pub value_done: bool,
}

impl<S> Wire<'_, '_, S> {
    pub fn header(&self) -> &'static [u8] {
        use OpenAIResponseSseEvent as E;
        match self.event {
            E::Created(_) => b"event: response.created\n",
            E::ItemAdded { .. } | E::FunctionAdded { .. } | E::ReasoningAdded { .. } => {
                b"event: response.output_item.added\n"
            }
            E::FunctionDelta { .. } => b"event: response.function_call_arguments.delta\n",
            E::FunctionDone { .. } => b"event: response.function_call_arguments.done\n",
            E::SummaryAdded { .. } => b"event: response.reasoning_summary_part.added\n",
            E::SummaryDelta { .. } => b"event: response.reasoning_summary_text.delta\n",
            E::SummaryDone { .. } if self.value_done => {
                b"event: response.reasoning_summary_text.done\n"
            }
            E::SummaryDone { .. } => b"event: response.reasoning_summary_part.done\n",
            E::PartAdded { .. } => b"event: response.content_part.added\n",
            E::Delta {
                part:
                    OutputPart::Text(_)
                    | OutputPart::AnnotatedText { .. }
                    | OutputPart::ScoredText { .. },
                ..
            } => b"event: response.output_text.delta\n",
            E::Delta {
                part: OutputPart::Refusal(_),
                ..
            } => b"event: response.refusal.delta\n",
            E::PartDone {
                part:
                    OutputPart::Text(_)
                    | OutputPart::AnnotatedText { .. }
                    | OutputPart::ScoredText { .. },
                ..
            } if self.value_done => b"event: response.output_text.done\n",
            E::PartDone {
                part: OutputPart::Refusal(_),
                ..
            } if self.value_done => b"event: response.refusal.done\n",
            E::PartDone { .. } => b"event: response.content_part.done\n",
            E::AnnotationAdded { .. } => b"event: response.output_text.annotation.added\n",
            E::ItemDone { .. } => b"event: response.output_item.done\n",
            E::Completed { .. } => b"event: response.completed\n",
            E::Incomplete { .. } => b"event: response.incomplete\n",
            E::Error(_) => b"event: error\n",
        }
    }
}

impl<S: AsRef<str>> Serialize for Wire<'_, '_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        use OpenAIResponseSseEvent as E;
        let mut map = serializer.serialize_map(None)?;
        let header = self.header();
        let name = std::str::from_utf8(&header[7..header.len() - 1]).expect("ASCII event header");
        map.serialize_entry("type", name)?;
        map.serialize_entry("sequence_number", &self.sequence)?;
        match self.event {
            E::Created(metadata) => map.serialize_entry(
                "response",
                &Snapshot {
                    metadata,
                    status: "in_progress",
                    output: Items(&[]),
                    usage: None,
                },
            )?,
            E::Completed {
                metadata,
                output,
                usage,
            }
            | E::Incomplete {
                metadata,
                output,
                usage,
            } => map.serialize_entry(
                "response",
                &Snapshot {
                    metadata,
                    status: if matches!(self.event, E::Incomplete { .. }) {
                        "incomplete"
                    } else {
                        "completed"
                    },
                    output: Items(output),
                    usage: usage.map(Into::into),
                },
            )?,
            E::ItemAdded {
                output_index,
                item_id,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry(
                    "item",
                    &NewItem {
                        kind: "message",
                        id: item_id,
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
                item_id,
                call_id,
                name,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry("item", &FunctionOutput::started(item_id, call_id, name))?;
            }
            E::ReasoningAdded {
                output_index,
                item_id,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry(
                    "item",
                    &NewReasoning {
                        kind: "reasoning",
                        id: item_id,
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
            E::PartAdded {
                output_index,
                content_index,
                part,
            }
            | E::PartDone {
                output_index,
                content_index,
                part,
            }
            | E::Delta {
                output_index,
                content_index,
                part,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry("content_index", content_index)?;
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
                content_index,
                annotation_index,
                annotation,
            } => {
                map.serialize_entry("output_index", output_index)?;
                map.serialize_entry("content_index", content_index)?;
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

struct Items<'a, S>(&'a [ResponseMessage<S>]);

impl<S: AsRef<str>> Serialize for Items<'_, S> {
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

struct Snapshot<'a, S: AsRef<str>> {
    metadata: &'a ResponseMetadata<S>,
    status: &'static str,
    output: Items<'a, S>,
    usage: Option<UsageOutput<'a, S>>,
}

impl<S: AsRef<str>> Serialize for Snapshot<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("object", "response")?;
        map.serialize_entry("id", self.metadata.id.as_ref())?;
        map.serialize_entry("model", self.metadata.model.as_ref())?;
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

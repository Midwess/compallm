use super::super::serialize::{ErrorOutput, ItemOutput, Part, UsageOutput};
use super::{OpenAIResponseSseEvent, OutputPart};
use crate::llm::text::component::{ResponseMessage, ResponseMetadata};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};

pub(super) struct Wire<'a, 'event, S> {
    pub event: &'a OpenAIResponseSseEvent<'event, S>,
    pub sequence: u64,
    pub item_id: &'a str,
    pub value_done: bool,
}

impl<S> Wire<'_, '_, S> {
    pub fn header(&self) -> &'static [u8] {
        use OpenAIResponseSseEvent as E;
        match self.event {
            E::Created(_) => b"event: response.created\n",
            E::ItemAdded { .. } => b"event: response.output_item.added\n",
            E::PartAdded { .. } => b"event: response.content_part.added\n",
            E::Delta {
                part: OutputPart::Text(_),
                ..
            } => b"event: response.output_text.delta\n",
            E::Delta {
                part: OutputPart::Refusal(_),
                ..
            } => b"event: response.refusal.delta\n",
            E::PartDone {
                part: OutputPart::Text(_),
                ..
            } if self.value_done => b"event: response.output_text.done\n",
            E::PartDone {
                part: OutputPart::Refusal(_),
                ..
            } if self.value_done => b"event: response.refusal.done\n",
            E::PartDone { .. } => b"event: response.content_part.done\n",
            E::ItemDone { .. } => b"event: response.output_item.done\n",
            E::Completed { .. } => b"event: response.completed\n",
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
            } => map.serialize_entry(
                "response",
                &Snapshot {
                    metadata,
                    status: "completed",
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
                map.serialize_entry("item", &ItemOutput::from((self.item_id, *item)))?;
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
                    let (OutputPart::Text(text) | OutputPart::Refusal(text)) = part;
                    map.serialize_entry("delta", text)?;
                    if matches!(part, OutputPart::Text(_)) {
                        map.serialize_entry("logprobs", &[(); 0])?;
                    }
                } else if self.value_done {
                    match part {
                        OutputPart::Text(text) => {
                            map.serialize_entry("text", text)?;
                            map.serialize_entry("logprobs", &[(); 0])?;
                        }
                        OutputPart::Refusal(refusal) => map.serialize_entry("refusal", refusal)?,
                    }
                } else {
                    let part = match part {
                        OutputPart::Text(text) => Part::text(text),
                        OutputPart::Refusal(refusal) => Part::Refusal { refusal },
                    };
                    map.serialize_entry("part", &part)?;
                }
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

struct Items<'a, S>(&'a [ResponseMessage<S>]);

impl<S: AsRef<str>> Serialize for Items<'_, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> Result<T::Ok, T::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for item in self.0 {
            let id = item
                .id
                .as_ref()
                .ok_or_else(|| serde::ser::Error::custom("missing output item id"))?;
            seq.serialize_element(&ItemOutput::from((id.as_ref(), item)))?;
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
        map.serialize_entry("output", &self.output)?;
        map.serialize_entry("usage", &self.usage)?;
        map.serialize_entry("error", &Option::<&str>::None)?;
        map.end()
    }
}

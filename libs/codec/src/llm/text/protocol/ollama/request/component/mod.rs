mod calls;
mod identity;
mod message;
mod settings;

pub(super) use identity::Calls;
pub(super) use message::{MessageInput, MessageOutput};
pub(super) use settings::{Options, Thinking, retain_stop, schema_format};

use crate::llm::text::component::{Collection, ToolDefinition};
use crate::llm::text::protocol::copenai::request::ToolWire;

pub(super) struct ToolsOutput<'a, S>(pub &'a Collection<ToolDefinition<S>, S>);

impl<S: serde::Serialize + AsRef<str>> serde::Serialize for ToolsOutput<'_, S> {
    fn serialize<R: serde::Serializer>(&self, serializer: R) -> Result<R::Ok, R::Error> {
        use serde_with::SerializeAs;
        match self.0 {
            Collection::Single(tool) => {
                <[ToolWire<S>]>::serialize_as(std::slice::from_ref(tool), serializer)
            }
            Collection::Owned(tools) => <[ToolWire<S>]>::serialize_as(tools, serializer),
            Collection::View(view) => view.serialize(serializer),
        }
    }
}

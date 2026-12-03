pub(in crate::llm::text::protocol) use message::ContentVisitor;
mod collection;
mod message;
pub(in crate::llm::text::protocol::copenai) use collection::CollectionWire;
mod provider;
mod reasoning;
mod response_format;
mod serialize;
mod stop;
mod stream_options;
mod tool_choice;
mod tools;

pub(super) use provider::ProviderWire;
pub(super) use reasoning::ConfiguredReasoning;
pub(super) use reasoning::ReasoningWire;
pub(super) use response_format::FormatInput;
pub(super) use response_format::ResponseFormatWire;
pub(super) use serialize::Request;
pub(super) use stop::StopWire;
pub(super) use stop::Stops;
pub(super) use stream_options::StreamOptionsWire;
pub(super) use tool_choice::FunctionChoice;
pub(super) use tool_choice::ToolChoiceWire;
pub(in crate::llm::text::protocol) use tools::ToolWire;

pub(super) use message::MessageInput;
pub(in crate::llm::text::protocol::copenai) use message::MessageWire;
pub(in crate::llm::text::protocol::copenai) use message::{
    ReasoningInput, ReasoningWire as ReasoningDetailWire, ToolCallInput,
};
pub(in crate::llm::text::protocol) use tools::ChatTools;

pub(in crate::llm::text::protocol) use message::serialize_chat_request_message;

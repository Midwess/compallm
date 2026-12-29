pub(in crate::llm::text::protocol) use component::ContentVisitor;
pub(in crate::llm::text::protocol) use component::{ChatTools, ToolWire};
mod component;
pub(super) use component::{
    CollectionWire, MessageWire, ReasoningDetailWire, ReasoningInput, ToolCallInput, ToolCallWire,
};
pub mod decoder;
pub mod encoder;

pub use decoder::{CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestDecoderConfiguration};
pub use encoder::{
    CompatibleOpenAIRequestEncoder, CompatibleOpenAIRequestEncoderConfiguration, RequestEncodeError,
};

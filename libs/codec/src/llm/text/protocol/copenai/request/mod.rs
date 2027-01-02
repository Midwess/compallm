pub(in crate::llm::text::protocol) use component::ContentVisitor;
pub(in crate::llm::text::protocol) use component::{ChatTools, ToolWire};
mod component;
pub(super) use component::{
    CollectionWire, MessageWire, ReasoningDetailWire, ReasoningInput, ToolCallInput,
};
pub mod decoder;
pub mod encoder;
mod fallback;

pub use decoder::{CompatibleOpenAIRequestDecoder, CompatibleOpenAIRequestDecoderConfiguration};
pub use encoder::{
    CompatibleOpenAIRequestEncoder, CompatibleOpenAIRequestEncoderConfiguration, RequestEncodeError,
};

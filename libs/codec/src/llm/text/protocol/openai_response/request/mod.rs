mod component;
pub mod decoder;
pub mod encoder;
mod fallback;

pub use decoder::OpenAIResponseRequestDecoder;
pub use encoder::{
    OpenAIResponseRequestEncoder, OpenAIResponseRequestEncoderConfiguration, RequestEncodeError,
};

/// Decodes the value of a top-level `instructions` field.
pub fn decode_instructions(
    source: &str,
) -> Result<Vec<crate::llm::text::component::TextRequestComponent>, crate::decoder::DecoderError> {
    fallback::field("instructions", crate::json::JsonView::try_from(source)?)
}

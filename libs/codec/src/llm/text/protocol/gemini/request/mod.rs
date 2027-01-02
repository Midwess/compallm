//! Request codec for the JSON body shared by generateContent and streamGenerateContent.

mod component;
pub mod decoder;
pub mod encoder;
mod fallback;

pub use decoder::GeminiRequestDecoder;
pub use encoder::{GeminiRequestEncoder, GeminiRequestEncoderConfiguration, RequestEncodeError};

/// Decodes the value of a top-level `systemInstruction` field.
pub fn decode_instruction(
    source: &str,
) -> Result<Vec<crate::llm::text::component::TextRequestComponent>, crate::decoder::DecoderError> {
    fallback::field(
        "systemInstruction",
        crate::json::JsonView::try_from(source)?,
    )
}

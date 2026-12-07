//! Request codec for the JSON body shared by generateContent and streamGenerateContent.

mod component;
pub mod decoder;
pub mod encoder;

pub use decoder::GeminiRequestDecoder;
pub use encoder::{GeminiRequestEncoder, GeminiRequestEncoderConfiguration, RequestEncodeError};

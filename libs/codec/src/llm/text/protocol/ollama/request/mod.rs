//! JSON chat request body shared by streaming and non-streaming calls.

mod component;
pub mod decoder;
pub mod encoder;

pub use decoder::OllamaRequestDecoder;
pub use encoder::{OllamaRequestEncoder, OllamaRequestEncoderConfiguration, RequestEncodeError};

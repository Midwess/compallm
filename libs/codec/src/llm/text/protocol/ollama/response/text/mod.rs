//! Single-document JSON chat responses when streaming is disabled.

mod decoder;
mod encoder;

pub use decoder::{OllamaTextResponseDecodeError, OllamaTextResponseDecoder};
pub use encoder::OllamaTextResponseEncoder;

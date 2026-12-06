//! Native Ollama chat streaming with one JSON object per line.

mod decoder;
mod encoder;

pub use decoder::{OllamaNdjsonResponseDecodeError, OllamaNdjsonResponseDecoder};
pub use encoder::OllamaNdjsonResponseEncoder;

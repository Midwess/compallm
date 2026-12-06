//! Single-document JSON responses from generateContent.

mod decoder;
mod encoder;

pub use decoder::GeminiTextResponseDecoder;
pub use encoder::GeminiTextResponseEncoder;

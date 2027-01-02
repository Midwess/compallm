//! Response framing for the shared GenerateContentResponse payload.

pub mod sse;
pub mod text;

mod output;
mod wire;

pub(in crate::llm::text) use wire::Usage as GeminiUsage;

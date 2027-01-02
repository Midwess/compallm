//! Module layout for the native Gemini GenerateContent codec.

mod parts;
pub mod request;
pub mod response;

pub(in crate::llm::text) use parts::CALL_SIGNATURE;

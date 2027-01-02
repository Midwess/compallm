mod buffer;
mod entry;
mod request_stream;

#[cfg(test)]
#[path = "../../tests/connection/mod.rs"]
mod tests;

pub use buffer::ConnectionStorage;
pub(crate) use buffer::{ChunkBuffer, ChunkTarget, ChunkWriter};
pub use entry::Connection;
pub(crate) use request_stream::RetentionWriteError;

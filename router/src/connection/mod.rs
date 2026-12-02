mod buffer;
mod entry;
mod header;
mod request_stream;
mod ring_buffers;
mod tcp_reader;

#[cfg(test)]
#[path = "../../tests/connection/mod.rs"]
mod tests;

pub(crate) use buffer::BufferPool;
pub use buffer::ConnectionStorage;
pub use entry::Connection;
pub use header::RequestHeader;
pub use ring_buffers::{RING_BUFFER_BYTES, RingBuffers, RingChunk};

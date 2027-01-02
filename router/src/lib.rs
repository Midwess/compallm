//! A TCP router backed by SEC and Tokio.
pub mod connection;
pub mod router;

pub const IO_BUFFER_BYTES: usize = 64 * 1024;

pub use connection::Connection;
pub use router::{
    ConnectionEvent, Protocol, Router, RouterConfig, RouterError, events, is_llm_target, protocol,
    usage,
};
pub use sec;

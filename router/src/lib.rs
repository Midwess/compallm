//! A TCP router backed by SEC and io_uring.
pub mod connection;
pub mod router;

pub use connection::Connection;
pub use router::{ConnectionEvent, Protocol, Router, events, is_llm_target, protocol};
pub use sec;

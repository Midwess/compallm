//! A TCP router backed by SEC and Tokio.
pub mod connection;
pub mod router;

pub use connection::Connection;
pub use router::{
    ConnectionEvent, Protocol, Router, RouterConfig, events, is_llm_target, protocol,
};
pub use sec;

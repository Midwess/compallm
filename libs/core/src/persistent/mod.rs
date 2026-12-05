//! Persistence contracts and scoped execution contexts.

pub mod connection;
pub mod db_context;
pub mod dictionary;
pub mod facing_model;
pub mod integrated_provider;
pub mod invitation;
pub mod organization;
pub mod router;
pub mod session;
pub mod user;

pub use connection::{Connection, ConnectionError};
pub use db_context::{DbContext, PermissionError, PermissionLoader};

pub mod preference;

pub mod storage;

pub mod analytics;
pub mod onboarding;

pub mod passkey;

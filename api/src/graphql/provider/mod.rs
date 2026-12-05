pub mod catalog;
pub mod input;
pub mod scalar;

mod r#type;
pub use r#type::{IntegratedModel, IntegratedProvider};
pub mod capability;
pub mod configuration;
pub mod pricing;

pub mod mutation;
pub mod query;

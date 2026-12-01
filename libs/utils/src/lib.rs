//! Reusable stateless helpers. Domain behavior belongs on its owning type.

pub mod email;
pub mod input;
#[cfg(feature = "rayon")]
pub mod rayon_ext;
pub mod text;
pub mod time;

pub mod contract;

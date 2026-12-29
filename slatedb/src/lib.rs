#[cfg(feature = "server")]
mod config;
#[cfg(feature = "server")]
mod di;
#[cfg(feature = "server")]
pub mod operations;

#[cfg(feature = "server")]
pub use {
    config::SlateDbConfig,
    di::Di,
    operations::{admin::AdminService, db::DbService},
};

pub mod proto {
    tonic::include_proto!("slatedb.v1");
}

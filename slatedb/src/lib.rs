mod config;
mod di;
pub mod operations;

pub use config::SlateDbConfig;
pub use di::Di;
pub use operations::admin::AdminService;
pub use operations::db::DbService;

pub mod proto {
    tonic::include_proto!("slatedb.v1");
}

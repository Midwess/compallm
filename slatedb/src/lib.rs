mod config;
mod di;
mod middleware;
pub mod operations;

pub use config::SlateDbConfig;
pub use di::Di;
pub use middleware::PasswordAuth;
pub use operations::admin::AdminService;
pub use operations::db::DbService;

pub mod proto {
    tonic::include_proto!("slatedb.v1");
}

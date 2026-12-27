use slatedb_grpc::{
    Di,
    proto::{slate_db_admin_server::SlateDbAdminServer, slate_db_server::SlateDbServer},
};
use std::net::{Ipv4Addr, SocketAddr};
use tonic::transport::Server;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let di = Di::from_env().await?;
    let config = di.config();
    eprintln!("Disk storage threshold: {}", config.disk_storage_threshold);
    eprintln!("S3 host: {}", config.s3_endpoint.host().unwrap_or_default());
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, config.grpc_port.get()));
    let (data, admin) = di.into_services();
    Server::builder()
        .add_service(SlateDbServer::new(data))
        .add_service(SlateDbAdminServer::new(admin))
        .serve(address)
        .await?;
    Ok(())
}

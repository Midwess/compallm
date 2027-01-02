pub type UsageServer = tokio::task::JoinHandle<Result<(), tonic::transport::Error>>;

pub async fn serve_usage() -> anyhow::Result<(std::sync::Arc<slatedb::Db>, String, UsageServer)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let store = std::sync::Arc::new(slatedb::object_store::memory::InMemory::new());
    let db = std::sync::Arc::new(slatedb::Db::open("usage", store).await?);
    let auth = slatedb_grpc::PasswordAuth::new("usage-password").map_err(anyhow::Error::msg)?;
    let server = tonic::transport::Server::builder()
        .layer(tonic::service::InterceptorLayer::new(auth))
        .add_service(slatedb_grpc::proto::slate_db_server::SlateDbServer::new(
            slatedb_grpc::DbService::new(db.clone()),
        ))
        .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener));
    Ok((db, endpoint, tokio::spawn(server)))
}

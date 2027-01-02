use slatedb_grpc::{
    Di,
    proto::{slate_db_admin_server::SlateDbAdminServer, slate_db_server::SlateDbServer},
};
use std::net::{Ipv4Addr, SocketAddr};
use tokio::net::TcpListener;
use tonic::service::{InterceptorLayer, Routes};
use vanguard_sdk::{
    AdminClient, HelloVerifier, Listener, Protocol, ReplicaDefinition, ReplicaDestination,
    ReplicaGroupDefinition, ReplicaStatus, RouteDefinition, ServiceRules, VanguardListener,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let di = Di::from_env().await?;
    let config = di.config();
    if config.disk_storage_threshold == 0 {
        eprintln!("Disk cache disabled");
    } else {
        eprintln!(
            "Disk cache target: {} bytes at {}",
            config.disk_storage_threshold,
            config.disk_cache_dir.display(),
        );
    }
    eprintln!("S3 host: {}", config.s3_endpoint.host().unwrap_or_default());
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, config.grpc_port.get()));
    let listener = TcpListener::bind(address).await?;
    let gateway = AdminClient::new(&config.vanguard_admin_url, &config.vanguard_replica_id)?;
    let destination = match &config.vanguard_replica_url {
        Some(url) => {
            let uri: http::Uri = url.parse()?;
            if uri.scheme_str() != Some("grpc") || uri.host().is_none() {
                return Err("SLATEDB_VANGUARD_REPLICA_URL must be a grpc:// URL".into());
            }
            ReplicaDestination::url(url)
        }
        None => ReplicaDestination::DetectIp {
            port: listener.local_addr()?.port(),
            protocol: Protocol::Grpc,
        },
    };
    let rules = ServiceRules {
        retries: Some(0),
        routes: [
            ("slatedb-data", "/slatedb.v1.SlateDb/"),
            ("slatedb-admin", "/slatedb.v1.SlateDbAdmin/"),
        ]
        .into_iter()
        .map(|(name, path)| RouteDefinition {
            name: name.into(),
            path_prefix: Some(path.into()),
            methods: vec!["POST".into()],
            listeners: vec![Listener::Group("slatedb".into())],
            replica_groups: vec![ReplicaGroupDefinition {
                name: "default".into(),
                priority: 0,
            }],
            ..Default::default()
        })
        .collect(),
        ..Default::default()
    };
    let registration = gateway
        .register(
            "compallm-slatedb",
            env!("CARGO_PKG_VERSION"),
            &rules,
            &ReplicaDefinition {
                destination,
                weight: 1,
                groups: vec!["default".into()],
                readiness_path: None,
            },
        )
        .await?;
    if registration.status != ReplicaStatus::Current {
        return Err(format!(
            "Vanguard did not activate compallm-slatedb: {:?}",
            registration.reason
        )
        .into());
    }
    let verifier = HelloVerifier::new(&gateway, &registration)?;
    let listener = VanguardListener::from_tokio(listener, verifier)?;
    let auth = InterceptorLayer::new(config.auth.clone());
    let (data, admin) = di.into_services();
    let routes = Routes::default()
        .add_service(SlateDbServer::new(data))
        .add_service(SlateDbAdminServer::new(admin))
        .into_axum_router()
        .layer(auth);
    vanguard_sdk::serve_with_shutdown(listener, routes, async {
        shutdown_signal().await;
        if let Err(error) = gateway.deregister().await {
            eprintln!("Could not deregister SlateDB from Vanguard: {error}");
        }
    })
    .await;
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = terminate.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

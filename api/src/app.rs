use async_trait::async_trait;
use axum::Router as AxumRouter;
use compallm_postgres::{Migrator, init_id_generator};
use loco_rs::boot::ServeParams;
use loco_rs::{
    Result,
    app::{AppContext, Hooks, Initializer},
    bgworker::Queue,
    boot::{BootResult, StartMode, create_app},
    config::Config,
    controller::AppRoutes,
    environment::Environment,
    task::Tasks,
};
use serde::Deserialize;
use std::path::Path;
use vanguard_sdk::{
    AdminClient, HelloVerifier, Protocol, ReplicaDefinition, ReplicaDestination,
    ReplicaGroupDefinition, ReplicaStatus, RouteDefinition, ServiceRules, VanguardListener,
};

use compallm_api::di::Di;

pub struct App;

#[derive(Deserialize)]
#[serde(default)]
struct VanguardSettings {
    admin_url: String,
    replica_id: String,
    service: String,
    replica_url: String,
}

impl Default for VanguardSettings {
    fn default() -> Self {
        Self {
            admin_url: "http://127.0.0.1:8081".into(),
            replica_id: "compallm-api-development".into(),
            service: "compallm-api".into(),
            replica_url: String::new(),
        }
    }
}

impl App {
    pub(crate) fn with_api_fallback(router: AxumRouter) -> AxumRouter {
        let not_found = || async {
            (
                axum::http::StatusCode::NOT_FOUND,
                axum::Json(serde_json::json!({ "message": "API endpoint not found" })),
            )
        };
        router
            .route("/api", axum::routing::any(not_found))
            .route("/api/{*unmatched}", axum::routing::any(not_found))
    }

    // Loco owns this framework error type; keep its required API at this boundary.
    #[allow(clippy::result_large_err)]
    pub(crate) async fn tcp_listener(port: i32) -> Result<tokio::net::TcpListener> {
        let start = u16::try_from(port)
            .ok()
            .filter(|port| (1..=50100).contains(port))
            .ok_or_else(|| {
                loco_rs::Error::Message("API starting port must be between 1 and 50100".into())
            })?;
        let listener = compallm_api::http::listener::bind_tcp_listener(start)
            .await
            .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        let address = listener.local_addr()?;
        tracing::info!(requested_port=start,port=address.port(),binding=%address.ip(),
            url=%format!("http://localhost:{}",address.port()),"API server listening");
        Ok(listener)
    }
}

#[async_trait]
impl Hooks for App {
    fn app_name() -> &'static str {
        env!("CARGO_CRATE_NAME")
    }

    fn app_version() -> String {
        format!(
            "{} ({})",
            env!("CARGO_PKG_VERSION"),
            option_env!("BUILD_SHA")
                .or(option_env!("GITHUB_SHA"))
                .unwrap_or("dev")
        )
    }

    async fn boot(
        mode: StartMode,
        environment: &Environment,
        config: Config,
    ) -> Result<BootResult> {
        create_app::<Self, Migrator>(mode, environment, config).await
    }

    async fn load_config(environment: &Environment) -> Result<Config> {
        environment.load_from_folder(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../config")))
    }

    async fn serve(app: AxumRouter, ctx: &AppContext, serve_params: &ServeParams) -> Result<()> {
        let listener = Self::tcp_listener(serve_params.port).await?;
        let router_config = Di::instance().router_config(ctx.db.clone())?;
        let shutdown_context = ctx.clone();
        let settings: VanguardSettings = serde_json::from_value(
            ctx.config
                .settings
                .as_ref()
                .and_then(|settings| settings.get("vanguard"))
                .cloned()
                .unwrap_or_default(),
        )
        .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        let address = listener.local_addr()?;
        let admin = AdminClient::new(&settings.admin_url, &settings.replica_id)
            .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        let group = ReplicaGroupDefinition {
            name: "default".into(),
            priority: 0,
        };
        let rules = ServiceRules {
            read_timeout_ms: Some(150_000),
            routes: vec![
                RouteDefinition {
                    name: "api".into(),
                    path_prefix: Some("/api".into()),
                    preserve_host: true,
                    methods: vec![],
                    listeners: vec![vanguard_sdk::Listener::Proxy],
                    replica_groups: vec![group.clone()],
                    ..Default::default()
                },
                RouteDefinition {
                    name: "llm-openai".into(),
                    path_prefix: Some("/v1".into()),
                    methods: vec![],
                    listeners: vec![vanguard_sdk::Listener::Proxy],
                    replica_groups: vec![group.clone()],
                    ..Default::default()
                },
                RouteDefinition {
                    name: "llm-gemini".into(),
                    path_prefix: Some("/v1beta/models".into()),
                    methods: vec![],
                    listeners: vec![vanguard_sdk::Listener::Proxy],
                    replica_groups: vec![group.clone()],
                    ..Default::default()
                },
                RouteDefinition {
                    name: "llm-ollama".into(),
                    path_prefix: Some("/api/chat".into()),
                    methods: vec![],
                    listeners: vec![vanguard_sdk::Listener::Proxy],
                    replica_groups: vec![group],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let destination = if settings.replica_url.is_empty() {
            ReplicaDestination::DetectIp {
                port: address.port(),
                protocol: Protocol::Http,
            }
        } else {
            ReplicaDestination::url(settings.replica_url)
        };
        let replica = ReplicaDefinition {
            destination,
            weight: 1,
            groups: vec!["default".into()],
            readiness_path: None,
        };
        let registration = admin
            .register(
                &settings.service,
                env!("CARGO_PKG_VERSION"),
                &rules,
                &replica,
            )
            .await
            .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        if registration.status != ReplicaStatus::Current {
            return Err(loco_rs::Error::Message(format!(
                "Vanguard did not activate {}: {:?}",
                settings.service, registration.reason
            )));
        }
        let verifier = HelloVerifier::new(&admin, &registration)
            .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        let listener = VanguardListener::from_tokio(listener, verifier)
            .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        compallm_api::http::server::serve_vanguard(listener, app, router_config, async move {
            loco_rs::boot::shutdown_signal().await;
            let _ = admin.deregister().await;
            Self::on_shutdown(&shutdown_context).await;
        })
        .await?;
        Ok(())
    }

    async fn initializers(_ctx: &AppContext) -> Result<Vec<Box<dyn Initializer>>> {
        Ok(vec![])
    }

    async fn before_run(ctx: &AppContext) -> Result<()> {
        if ctx.config.database.auto_migrate || ctx.config.database.dangerously_recreate {
            loco_rs::db::migrate::<db_lock::Migrator>(&ctx.db).await?;
        }
        Ok(())
    }

    async fn after_context(ctx: AppContext) -> Result<AppContext> {
        init_id_generator(Self::app_name())
            .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        Di::init(&ctx).await?;
        tokio::spawn(async {
            let di = Di::instance();
            loop {
                let timer = hero::cancellation::CancellationToken::timeout(
                    std::time::Duration::from_secs(60),
                );
                tokio::select! {
                    _ = di.cleanup_cancellation.cancelled() => break,
                    _ = timer.cancelled() => {
                        if di.passkey_service().cleanup().await.is_err() {
                            tracing::warn!("passkey cleanup failed");
                        }
                    }
                }
            }
        });
        if let Some(worker) = Di::instance().mailing_worker() {
            use loco_rs::bgworker::BackgroundWorker;
            tokio::spawn(async move {
                if worker.perform(()).await.is_err() {
                    tracing::error!("mailing worker stopped unexpectedly");
                }
            });
        }
        Ok(ctx)
    }

    async fn on_shutdown(_ctx: &AppContext) {
        Di::instance().cleanup_cancellation.cancel();
        if let Some(service) = Di::instance().mailing_service() {
            service.shutdown().await;
        }
    }

    async fn before_routes(ctx: &AppContext) -> Result<AxumRouter<AppContext>> {
        use axum::{
            Extension, Json,
            extract::{DefaultBodyLimit, State, rejection::JsonRejection},
            middleware::{from_fn, from_fn_with_state},
            routing::post,
        };
        use compallm_api::{
            graphql::{ApplicationSchema, GraphqlContext, endpoint},
            http::{
                authentication::{AuthenticationContext, CookieDelivery, UserContext},
                authorization::AuthorizationContext,
                middleware::{AuthenticationMiddleware, AuthorizationMiddleware},
            },
        };
        use juniper::http::GraphQLRequest;

        async fn graphql_handler(
            State(schema): State<ApplicationSchema>,
            Extension(di): Extension<&'static Di>,
            Extension(user): Extension<UserContext>,
            Extension(authentication): Extension<std::sync::Arc<AuthenticationContext>>,
            Extension(delivery): Extension<CookieDelivery>,
            Extension(authorization): Extension<AuthorizationContext>,
            request: std::result::Result<Json<GraphQLRequest>, JsonRejection>,
        ) -> axum::response::Response {
            let context = GraphqlContext::new(di, user, authentication, delivery, authorization);
            endpoint::handle(schema, context, request).await
        }

        let di = Di::instance();
        let mut router = AxumRouter::new().route(
            "/api/graphql",
            post(graphql_handler)
                .with_state(di.graphql_schema().clone())
                .layer(Extension(di))
                .route_layer(from_fn(AuthorizationMiddleware::handle))
                .route_layer(from_fn_with_state(
                    di.authentication().clone(),
                    AuthenticationMiddleware::handle,
                ))
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(
                    di.max_request_body_bytes(),
                ))
                .layer::<_, std::convert::Infallible>(
                    tower_http::decompression::RequestDecompressionLayer::new()
                        .no_br()
                        .no_deflate()
                        .no_zstd(),
                )
                .layer::<_, std::convert::Infallible>(
                    tower_http::limit::RequestBodyLimitLayer::new(di.max_request_body_bytes()),
                )
                .layer(
                    tower_http::compression::CompressionLayer::new()
                        .no_deflate()
                        .no_zstd()
                        .quality(tower_http::CompressionLevel::Precise(4)),
                ),
        );
        router = router.route(
            "/api/invitations/open",
            axum::routing::get(compallm_api::http::invitation::open).with_state(di),
        );
        if ctx.environment == Environment::Development {
            router = router.route("/api/graphiql", axum::routing::get(endpoint::graphiql));
        }
        Ok(router)
    }

    async fn after_routes(router: AxumRouter, _ctx: &AppContext) -> Result<AxumRouter> {
        let router = Self::with_api_fallback(router).layer(axum::middleware::from_fn(
            compallm_api::http::invitation::redact_query,
        ));
        Ok(router)
    }

    fn routes(_ctx: &AppContext) -> AppRoutes {
        AppRoutes::empty()
    }

    async fn connect_workers(_ctx: &AppContext, _queue: &Queue) -> Result<()> {
        Ok(())
    }

    fn register_tasks(_tasks: &mut Tasks) {}

    async fn truncate(_ctx: &AppContext) -> Result<()> {
        Ok(())
    }

    async fn seed(_ctx: &AppContext, _base: &Path) -> Result<()> {
        Ok(())
    }
}

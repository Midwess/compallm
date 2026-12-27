pub mod error;
pub mod events;
pub mod handler;
mod reject;
mod route_health;

use crate::connection::{ChunkBuffer, Connection};
use compallm_core::integrated::ProviderCredentialCipher;
use handler::authorization::{self, GatewayAuthentication, LlmVerificationKey};
use handler::decode_request::{self, RequestDecode, RequestRejection};
use handler::forward_request::{self, Upstream, UpstreamResponse};
use handler::forward_response::{self, ResponseBuffers};
use handler::select_provider::{ExcludedRoutes, SelectedProvider};
use handler::select_response_codec::{self, ResponseCodecs};
use hero::cancellation::CancellationToken;
use protocol::RequestProtocol;
use sea_orm::DatabaseConnection;
use sec::{Components, Orchestrator, World};
use std::time::Duration;

pub use error::RouterError;
pub use events::ConnectionEvent;
pub use handler::protocol;
pub use protocol::{Protocol, is_llm_target};

#[derive(Clone)]
pub struct RouterConfig {
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    upstream: Upstream,
    route_unavailable_duration: Duration,
}

impl RouterConfig {
    pub fn new(
        database: DatabaseConnection,
        llm_verification_key: [u8; 32],
        cipher: Option<&'static ProviderCredentialCipher>,
        route_unavailable_duration: Duration,
    ) -> Result<Self, RouterError> {
        Ok(Self {
            database,
            llm_verification_key,
            upstream: Upstream::new(cipher)?,
            route_unavailable_duration,
        })
    }
}

/// Runs the Router schedule on the worker that owns the TCP connection.
pub struct Router {
    world: World,
    route_unavailable_duration: Duration,
}

impl Router {
    pub fn new(config: RouterConfig) -> Self {
        let mut world = World::default();
        world.insert_resource(config.database);
        world.insert_resource(LlmVerificationKey(config.llm_verification_key));
        world.insert_resource(config.upstream);
        world.insert_resource(route_health::CooldownDuration(
            config.route_unavailable_duration,
        ));
        Self {
            world,
            route_unavailable_duration: config.route_unavailable_duration,
        }
    }

    /// Drives the connection on the current worker.
    pub async fn on_connection(&self, connection: Connection) -> Result<(), RouterError> {
        use ConnectionEvent::{
            DecodeRequest, ForwardRequest, ForwardResponse, HeaderReceived, SelectProvider,
            SelectResponseCodec,
        };

        let schedule = Orchestrator::with_error(sec::orchestrator! {
            on HeaderReceived {
                async protocol::detect_protocol;
                async authorization::authorization;
            }
            on DecodeRequest { async decode_request::decode_request; }
            on SelectProvider { async handler::select_provider::select_provider; }
            on ForwardRequest { async forward_request::forward_request; }
            on SelectResponseCodec { async select_response_codec::select_response_codec; }
            on ForwardResponse { async forward_response::forward_response; }
        })
        .map_err(RouterError::Schedule)?;

        let mut components = Components::default();
        components.insert_bundle((
            connection,
            None::<RequestProtocol>,
            GatewayAuthentication::Ok(None),
            RequestDecode::default(),
            Err::<SelectedProvider, _>(RouterError::State("provider selection did not run")),
            ExcludedRoutes::default(),
            None::<UpstreamResponse>,
            None::<ResponseCodecs>,
        ));
        schedule
            .dispatch(&HeaderReceived, &mut components, &self.world)
            .await?;
        if Self::reject_request(&components).await? {
            return Ok(());
        }

        components.insert(ChunkBuffer::default());
        schedule
            .dispatch(&DecodeRequest, &mut components, &self.world)
            .await?;
        let rejection = match *components.read::<RequestDecode>()? {
            RequestDecode::Rejected(response) => Some(response),
            RequestDecode::Decoded { model: Some(_), .. } => None,
            RequestDecode::Decoded { model: None, .. } => Some(RequestRejection::BadRequest(
                "The request must specify a model.",
            )),
            RequestDecode::Pending => {
                return Err(RouterError::State("request decoding did not run"));
            }
        };
        if let Some(response) = rejection {
            return Self::write_request_rejection(&components, response).await;
        }

        let request_scope = CancellationToken::current_or_new();
        let database = self.world.resource::<DatabaseConnection>()?;
        let mut last_failure = None;
        let mut response_buffers_ready = false;
        loop {
            if request_scope.is_cancelled() {
                return Err(RouterError::UpstreamTimeout);
            }
            schedule
                .dispatch(&SelectProvider, &mut components, &self.world)
                .await?;
            let (route_id, is_probe) = {
                let selected = components.read::<Result<SelectedProvider, RouterError>>()?;
                match &*selected {
                    Ok(route) => (route.route_id, route.probe.is_some()),
                    Err(error) => {
                        let response = match error {
                            RouterError::RoutesUnavailable | RouterError::RouteNotFound => {
                                last_failure.unwrap_or_else(|| error.response())
                            }
                            _ => error.response(),
                        };
                        return Self::write_request_rejection(
                            &components,
                            RequestRejection::Response(response),
                        )
                        .await;
                    }
                }
            };
            let mut retries_left = if is_probe { 0 } else { 2 };
            loop {
                if request_scope.is_cancelled() {
                    return Err(RouterError::UpstreamTimeout);
                }
                let result = self
                    .forward_attempt(
                        &schedule,
                        &mut components,
                        &request_scope,
                        &mut response_buffers_ready,
                    )
                    .await;
                let Err(error) = result else {
                    return Ok(());
                };
                if !error.is_retryable_request() {
                    return Err(error);
                }
                if request_scope.is_cancelled() {
                    return Err(RouterError::UpstreamTimeout);
                }
                if retries_left == 0 {
                    if !is_probe
                        && let Err(error) = route_health::start_cooldown(
                            &database,
                            route_id,
                            self.route_unavailable_duration,
                        )
                        .await
                    {
                        return Self::write_request_rejection(
                            &components,
                            RequestRejection::Response(error.response()),
                        )
                        .await;
                    }
                    components.write::<ExcludedRoutes>()?.0.push(route_id);
                    last_failure = Some(error.response());
                    break;
                }
                retries_left -= 1;
                let delay = request_scope.child_timeout(Duration::from_secs(2));
                delay.cancelled().await;
            }
        }
    }

    async fn forward_attempt(
        &self,
        schedule: &Orchestrator<RouterError>,
        components: &mut Components,
        request_scope: &CancellationToken,
        response_buffers_ready: &mut bool,
    ) -> Result<(), RouterError> {
        use ConnectionEvent::{ForwardRequest, ForwardResponse, SelectResponseCodec};

        let result = async {
            schedule
                .dispatch(&ForwardRequest, components, &self.world)
                .await?;
            schedule
                .dispatch(&SelectResponseCodec, components, &self.world)
                .await
        }
        .await;
        let Err(error) = result else {
            if !*response_buffers_ready {
                components.insert(ResponseBuffers::default());
                *response_buffers_ready = true;
            }
            return schedule
                .dispatch(&ForwardResponse, components, &self.world)
                .await;
        };
        if request_scope.is_cancelled() {
            return Err(RouterError::UpstreamTimeout);
        }
        let probe = components
            .write::<Result<SelectedProvider, RouterError>>()?
            .as_mut()
            .ok()
            .and_then(|route| route.probe.take());
        if let Some(probe) = probe {
            let database = self.world.resource::<DatabaseConnection>()?;
            if error.failed_before_upstream_status() {
                probe.finish(&database, false).await?;
            } else {
                probe.release().await?;
            }
        }
        if error.is_retryable_request() {
            return Err(error);
        }
        let rejection = match error {
            RouterError::RequestDecode(_) | RouterError::RequestEncode(_) => {
                RequestRejection::BadRequest(
                    "The request could not be encoded for the selected provider.",
                )
            }
            _ => RequestRejection::Response(error.response()),
        };
        Self::write_request_rejection(components, rejection).await
    }
}

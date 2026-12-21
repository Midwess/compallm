pub mod error;
pub mod events;
pub mod handler;
mod reject;

use crate::connection::{ChunkBuffer, Connection};
use handler::authorization::{self, GatewayAuthentication, LlmVerificationKey};
use handler::decode_request::{self, RequestDecode, RequestRejection};
use handler::forward_request::{self, Upstream, UpstreamResponse};
use handler::forward_response::{self, ResponseBuffers};
use handler::select_provider::SelectedProvider;
use handler::select_response_codec::{self, ResponseDecoder, ResponseEncoder};
use protocol::RequestProtocol;
use sea_orm::DatabaseConnection;
use sec::{Components, Orchestrator, World};

pub use error::RouterError;
pub use events::ConnectionEvent;
pub use handler::protocol;
pub use protocol::{Protocol, is_llm_target};

#[derive(Clone)]
pub struct RouterConfig {
    database: DatabaseConnection,
    llm_verification_key: [u8; 32],
    upstream: Upstream,
}

impl RouterConfig {
    pub fn new(
        database: DatabaseConnection,
        llm_verification_key: [u8; 32],
        upstream: Upstream,
    ) -> Self {
        Self {
            database,
            llm_verification_key,
            upstream,
        }
    }
}

/// Runs the Router schedule on the worker that owns the TCP connection.
pub struct Router {
    world: World,
}

impl Router {
    pub fn new(config: RouterConfig) -> Self {
        let mut world = World::default();
        world.insert_resource(config.database);
        world.insert_resource(LlmVerificationKey(config.llm_verification_key));
        world.insert_resource(config.upstream);
        Self { world }
    }

    /// Drives the connection on the current worker.
    pub async fn on_connection(&self, connection: Connection) -> Result<(), RouterError> {
        use ConnectionEvent::{
            DecodeRequest, ForwardRequest, ForwardResponse, HeaderReceived, SelectProvider,
            SelectResponseCodec,
        };

        let schedule = Orchestrator::new(sec::orchestrator! {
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
            None::<RequestRejection>,
            None::<UpstreamResponse>,
            None::<ResponseDecoder>,
        ));
        schedule
            .dispatch(&HeaderReceived, &mut components, &self.world)
            .await
            .map_err(|error| RouterError::from_stage("HeaderReceived", error))?;
        if Self::reject_request(&components).await? {
            return Ok(());
        }

        components.insert_bundle((None::<ResponseEncoder>, ChunkBuffer::default()));
        schedule
            .dispatch(&DecodeRequest, &mut components, &self.world)
            .await
            .map_err(|error| RouterError::from_stage("DecodeRequest", error))?;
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

        schedule
            .dispatch(&SelectProvider, &mut components, &self.world)
            .await
            .map_err(|error| RouterError::from_stage("SelectProvider", error))?;
        schedule
            .dispatch(&ForwardRequest, &mut components, &self.world)
            .await
            .map_err(|error| RouterError::from_stage("ForwardRequest", error))?;
        if let Some(rejection) = *components.read::<Option<RequestRejection>>()? {
            return Self::write_request_rejection(&components, rejection).await;
        }
        schedule
            .dispatch(&SelectResponseCodec, &mut components, &self.world)
            .await
            .map_err(|error| RouterError::from_stage("SelectResponseCodec", error))?;
        components.insert(ResponseBuffers::default());
        schedule
            .dispatch(&ForwardResponse, &mut components, &self.world)
            .await
            .map_err(|error| RouterError::from_stage("ForwardResponse", error))
    }
}

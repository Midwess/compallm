pub mod events;
pub mod handler;
mod reject;

use crate::{IO_BUFFER_BYTES, connection::Connection};
use handler::authorization::{self, GatewayAuthentication, GatewayAuthorization};
use handler::decode_request::{self, RequestDecode, RequestRejection};
use handler::forward_request::{self, Upstream, UpstreamResponse};
use handler::forward_response::{self, ResponseBuffers};
use handler::response_string::ResponseString;
use handler::select_provider::SelectedProvider;
use handler::select_response_codec::{self, ResponseDecoder, ResponseEncoder};
use protocol::RequestProtocol;
use sea_orm::DatabaseConnection;
use sec::{Components, Orchestrator, World};
use std::{io, path::Path};

pub use events::ConnectionEvent;
pub use handler::protocol;
pub use protocol::{Protocol, is_llm_target};

const CHUNK_PREFIX: usize = IO_BUFFER_BYTES.ilog(16) as usize + 3;

struct ChunkBuffer(Box<[u8]>);

impl Default for ChunkBuffer {
    fn default() -> Self {
        Self(vec![0; CHUNK_PREFIX + IO_BUFFER_BYTES + 2].into_boxed_slice())
    }
}

impl ChunkBuffer {
    fn payload(&mut self) -> &mut [u8] {
        &mut self.0[CHUNK_PREFIX..CHUNK_PREFIX + IO_BUFFER_BYTES]
    }

    fn frame(&mut self, written: usize) -> &[u8] {
        let mut size = written;
        let mut start = CHUNK_PREFIX - 2;
        while size != 0 {
            start -= 1;
            self.0[start] = b"0123456789abcdef"[size & 15];
            size >>= 4;
        }
        self.0[CHUNK_PREFIX - 2] = b'\r';
        self.0[CHUNK_PREFIX - 1] = b'\n';
        self.0[CHUNK_PREFIX + written] = b'\r';
        self.0[CHUNK_PREFIX + written + 1] = b'\n';
        &self.0[start..CHUNK_PREFIX + written + 2]
    }
}

#[derive(Clone)]
pub struct RouterConfig {
    database: DatabaseConnection,
    authorization: GatewayAuthorization,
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
            authorization: GatewayAuthorization::new(llm_verification_key),
            upstream,
        }
    }

    pub fn enable_model_use_cache(&mut self, directory: &Path) -> io::Result<()> {
        self.authorization.enable_cache(directory)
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
        world.insert_resource(config.authorization);
        world.insert_resource(config.upstream);
        Self { world }
    }

    /// Drives the connection on the current worker.
    pub async fn on_connection(&self, connection: Connection) -> io::Result<()> {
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
        })?;

        let mut components = Components::default();
        components.insert_bundle((
            connection,
            None::<RequestProtocol>,
            GatewayAuthentication::Ok(None),
            RequestDecode::default(),
            Err::<SelectedProvider, _>(ResponseString::ServiceUnavailable),
            None::<RequestRejection>,
            None::<UpstreamResponse>,
            None::<ResponseDecoder>,
        ));
        schedule
            .dispatch(&HeaderReceived, &mut components, &self.world)
            .await?;
        if Self::reject_request(&components).await? {
            return Ok(());
        }

        components.insert_bundle((None::<ResponseEncoder>, ChunkBuffer::default()));
        schedule
            .dispatch(&DecodeRequest, &mut components, &self.world)
            .await?;
        let rejection = match *components.read::<RequestDecode>()? {
            RequestDecode::Rejected(response) => Some(response),
            RequestDecode::Decoded { model: Some(_), .. } => None,
            RequestDecode::Decoded { model: None, .. } => Some(RequestRejection::BadRequest(
                "The request must specify a model.",
            )),
            RequestDecode::Pending => return Err(io::Error::other("request decoding did not run")),
        };
        if let Some(response) = rejection {
            return Self::write_request_rejection(&components, response).await;
        }

        schedule
            .dispatch(&SelectProvider, &mut components, &self.world)
            .await?;
        schedule
            .dispatch(&ForwardRequest, &mut components, &self.world)
            .await?;
        if let Some(rejection) = *components.read::<Option<RequestRejection>>()? {
            return Self::write_request_rejection(&components, rejection).await;
        }
        schedule
            .dispatch(&SelectResponseCodec, &mut components, &self.world)
            .await?;
        components.insert(ResponseBuffers::default());
        schedule
            .dispatch(&ForwardResponse, &mut components, &self.world)
            .await
    }
}

pub mod events;
pub mod handler;
mod reject;

use crate::connection::Connection;
use handler::authorization::{self, GatewayAuthentication, LlmVerificationKey};
use protocol::RequestProtocol;
use sea_orm::DatabaseConnection;
use sec::{Components, Mut, Orchestrator, World};
use std::io;

pub use events::ConnectionEvent;
pub use handler::protocol;
pub use protocol::{Protocol, is_llm_target};

/// Runs the Router schedule on the worker that owns the TCP connection.
pub struct Router {
    world: World,
}

impl Router {
    /// Registers the database handle on the current worker.
    pub fn new(database: DatabaseConnection, llm_verification_key: [u8; 32]) -> Self {
        let mut world = World::default();
        world.insert_resource(database);
        world.insert_resource(LlmVerificationKey(llm_verification_key));
        Self { world }
    }

    /// Drives the connection on the current worker.
    pub async fn on_connection(&self, connection: Connection) -> io::Result<()> {
        use ConnectionEvent::{Connected, HeaderReceived};

        let schedule = Orchestrator::new(sec::orchestrator! {
            on HeaderReceived {
                async protocol::detect_protocol;
                async authorization::authorization;
            }
            on Connected { async write_placeholder_response; }
        })?;

        let mut components = Components::default();
        components.insert_bundle((
            connection,
            None::<RequestProtocol>,
            GatewayAuthentication::Ok(None),
        ));
        schedule
            .dispatch(&HeaderReceived, &mut components, &self.world)
            .await?;
        if Self::reject_request(&components).await? {
            return Ok(());
        }

        // TODO: Resolve and authorize the model, then stream inference and record usage.
        schedule
            .dispatch(&Connected, &mut components, &self.world)
            .await
    }
}

async fn write_placeholder_response(mut connection: Mut<'_, Connection>) -> io::Result<()> {
    let response: &[u8] =
        b"HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    connection.write_all(response).await.0
}

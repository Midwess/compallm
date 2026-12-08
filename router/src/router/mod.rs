pub mod events;
pub mod handler;

use crate::connection::Connection;
use handler::{authorization::CredentialHeaderValid, protocol::RequestProtocol};
use http::Method;
use sea_orm::DatabaseConnection;
use sec::{Components, Mut, Orchestrator, World};
use std::io;

pub use events::ConnectionEvent;
pub use handler::protocol::{Protocol, is_llm_target};

/// Runs the Router schedule on the worker that owns the TCP connection.
pub struct Router {
    world: World,
}

impl Router {
    /// Registers the database handle on the current worker.
    pub fn new(database: DatabaseConnection) -> Self {
        let mut world = World::default();
        world.insert_resource(database);
        Self { world }
    }

    /// Drives the connection on the current worker.
    pub async fn on_connection(&self, connection: Connection) -> io::Result<()> {
        use ConnectionEvent::{Connected, HeaderReceived};

        let schedule = Orchestrator::new(sec::orchestrator! {
            on HeaderReceived {
                async handler::protocol::detect_protocol;
                async handler::authorization::authorization;
                // TODO: Verify the caller credential before reading the request body.
            }
            on Connected { async write_placeholder_response; }
        })?;

        let mut components = Components::default();
        components.insert_bundle((
            connection,
            None::<RequestProtocol>,
            CredentialHeaderValid::default(),
        ));
        schedule
            .dispatch(&HeaderReceived, &mut components, &self.world)
            .await?;
        let rejection: Option<&[u8]> = if components.read::<Option<RequestProtocol>>()?.is_none() {
            Some(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        } else if components.read::<Connection>()?.method() != Method::POST {
            Some(b"HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        } else if !components.read::<CredentialHeaderValid>()?.0 {
            Some(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        } else {
            None
        };
        if let Some(response) = rejection {
            return components
                .write::<Connection>()?
                .write_all(response)
                .await
                .0;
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

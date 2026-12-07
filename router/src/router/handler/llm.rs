use super::authorization::{CredentialHeaderValid, authorization};
pub use super::protocol::{RequestDecoder, is_llm_target};
use super::protocol::{RequestProtocol, detect_protocol};
use crate::{
    Connection,
    ConnectionEvent::{Connected, HeaderReceived},
};
use http::Method;
use sec::{Components, Mut, Orchestrator, World};
use std::io;

pub(in crate::router) fn schedule() -> io::Result<Orchestrator> {
    Orchestrator::new(sec::orchestrator! {
        on HeaderReceived {
            async detect_protocol;
            async authorization;
            // TODO: Verify the caller credential before reading the request body.
        }
        on Connected { async write_placeholder_response; }
    })
}

pub(in crate::router) async fn respond(
    connection: Connection,
    schedule: &Orchestrator,
    world: &World,
) -> io::Result<()> {
    let mut components = Components::default();
    components.insert_bundle((
        connection,
        None::<RequestProtocol>,
        CredentialHeaderValid::default(),
    ));
    schedule
        .dispatch(&HeaderReceived, &mut components, world)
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
    schedule.dispatch(&Connected, &mut components, world).await
}

async fn write_placeholder_response(mut connection: Mut<'_, Connection>) -> io::Result<()> {
    let response: &[u8] =
        b"HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    connection.write_all(response).await.0
}

pub mod events;
pub mod handler;

use crate::connection::Connection;
use http::Uri;
use sec::{Components, Orchestrator, World};
use std::io;

pub use events::ConnectionEvent;

fn orchestrator() -> io::Result<(Orchestrator, World)> {
    use ConnectionEvent::{Connected, HeaderReady};
    use handler::{llm, request_header};

    let schedule = Orchestrator::new(sec::orchestrator! {
        on Connected { async request_header::read; }
        on HeaderReady { async llm::respond; }
    })?;

    Ok((schedule, World::default()))
}

/// Returns whether the request target belongs to the LLM Router.
pub fn is_llm_target(target: &str) -> bool {
    let uri;
    let path = if target.starts_with('/') {
        target
    } else {
        let Ok(parsed) = target.parse::<Uri>() else {
            return false;
        };
        uri = parsed;
        uri.path()
    };
    path.strip_prefix("/llm")
        .is_some_and(|suffix| matches!(suffix.as_bytes().first(), None | Some(b'/' | b'?')))
}

/// Runs the Router schedule on the worker that owns the TCP connection.
pub struct Router {
    schedule: Orchestrator,
    world: World,
}

impl Router {
    /// Builds the schedule and resources on the current worker.
    pub fn new() -> io::Result<Self> {
        let (schedule, world) = orchestrator()?;
        Ok(Self { schedule, world })
    }

    /// Drives the connection on the current worker.
    pub async fn on_connection(&self, connection: Connection) -> io::Result<()> {
        let mut components = Components::default();
        components.insert(connection);
        self.schedule
            .dispatch(&ConnectionEvent::Connected, &mut components, &self.world)
            .await
    }
}

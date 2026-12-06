pub mod events;
pub mod handler;

use crate::connection::Connection;
use sec::{Components, Orchestrator, World};
use std::io;

pub use events::ConnectionEvent;
pub use handler::llm::is_llm_target;

fn orchestrator() -> io::Result<(Orchestrator, World)> {
    use ConnectionEvent::Connected;

    let schedule = Orchestrator::new(sec::orchestrator! {
        on Connected { async handler::llm::respond; }
    })?;

    Ok((schedule, World::default()))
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

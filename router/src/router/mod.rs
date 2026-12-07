pub mod events;
pub mod handler;

use crate::connection::Connection;
use sec::{Orchestrator, World};
use std::io;

pub use events::ConnectionEvent;
pub use handler::protocol::{Protocol, is_llm_target};

/// Runs the Router schedule on the worker that owns the TCP connection.
pub struct Router {
    schedule: Orchestrator,
    world: World,
}

impl Router {
    /// Builds the schedule and resources on the current worker.
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            schedule: handler::llm::schedule()?,
            world: World::default(),
        })
    }

    /// Drives the connection on the current worker.
    pub async fn on_connection(&self, connection: Connection) -> io::Result<()> {
        handler::llm::respond(connection, &self.schedule, &self.world).await
    }
}

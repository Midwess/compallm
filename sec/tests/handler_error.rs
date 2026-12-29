use futures_lite::future::{block_on, yield_now};
use sec::{Components, Orchestrator, Read, World, orchestrator, orchestrator::HandlerPolling};
use std::io;

#[derive(PartialEq)]
struct Start;

#[derive(PartialEq)]
struct FollowUp;

#[derive(Debug)]
enum StepError {
    Infrastructure(io::Error),
    HandlerFailed,
}

impl From<io::Error> for StepError {
    fn from(error: io::Error) -> Self {
        Self::Infrastructure(error)
    }
}

async fn fail(_: Read<'_, u32>) -> Result<(), StepError> {
    yield_now().await;
    Err(StepError::HandlerFailed)
}

async fn complete() -> Result<(), StepError> {
    Ok(())
}

#[sec::stream_events]
async fn emit() -> Result<(), StepError> {
    yield_event!(FollowUp);
    Ok(())
}

#[test]
fn dispatch_preserves_handler_errors_in_parallel_and_follow_up_steps() -> io::Result<()> {
    let parallel = Orchestrator::with_error(orchestrator! {
        on Start { parallel { async complete; async fail; } }
    })?;
    let emitting = Orchestrator::with_error(orchestrator! {
        on Start { async emit; }
        on FollowUp { async fail; }
    })?;
    let mut components = Components::default();
    let world = World::default();
    assert!(matches!(
        block_on(parallel.dispatch(&Start, &mut components, &world)),
        Err(StepError::Infrastructure(error)) if error.kind() == io::ErrorKind::NotFound
    ));
    components.insert(1_u32);
    for schedule in [&parallel, &emitting] {
        for polling in [HandlerPolling::Auto, HandlerPolling::Bounded] {
            assert!(matches!(
                block_on(schedule.dispatch_with_polling(&Start, &mut components, &world, polling)),
                Err(StepError::HandlerFailed)
            ));
        }
    }
    Ok(())
}

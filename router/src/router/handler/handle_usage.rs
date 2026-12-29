use crate::router::RouterError;
use codec::llm::text::component::ResponseUsage;
use sec::{Mut, Read};
use std::cell::Cell;

#[derive(Default)]
pub(in crate::router) struct ReceivedUsage {
    pub(super) report: Cell<Option<ResponseUsage>>,
    pub(super) delivered: Cell<bool>,
}

#[derive(Default)]
pub(in crate::router) struct AttemptUsage(pub(super) Option<ResponseUsage>);

pub(in crate::router) async fn handle_usage(
    received: Read<'_, ReceivedUsage>,
    mut attempt: Mut<'_, AttemptUsage>,
) -> Result<(), RouterError> {
    let report = received
        .report
        .take()
        .ok_or(RouterError::State("usage event has no response usage"))?;
    attempt.0 = Some(report);
    Ok(())
}

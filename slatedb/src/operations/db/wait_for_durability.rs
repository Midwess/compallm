use super::{DbService, wire};
use crate::proto::WaitForDurabilityRequest;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: WaitForDurabilityRequest,
) -> Result<(), Status> {
    let sequence_number = wire::required(request.sequence_number, "sequence number")?;
    let mut status = service.db.subscribe();
    let current = status
        .wait_for(|status| status.durable_seq >= sequence_number || status.close_reason.is_some())
        .await
        .map_err(|_| Status::unavailable("SlateDB status is unavailable"))?;
    if current.durable_seq < sequence_number {
        return Err(Status::failed_precondition(
            "SlateDB closed before the write became durable",
        ));
    }
    Ok(())
}

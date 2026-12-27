use super::{DbService, wire};
use crate::proto::SnapshotRef;
use tonic::Status;

pub(super) async fn execute(service: &DbService, request: SnapshotRef) -> Result<(), Status> {
    let id = wire::id(request.id)?;
    service
        .handles()?
        .snapshots
        .remove(&id)
        .ok_or_else(|| Status::not_found("snapshot not found"))?;
    Ok(())
}

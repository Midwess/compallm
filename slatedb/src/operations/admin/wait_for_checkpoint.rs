use super::AdminService;
use crate::proto::{Checkpoint, CheckpointRef};
use tonic::Status;
use uuid::Uuid;

pub(super) async fn execute(
    service: &AdminService,
    reference: CheckpointRef,
) -> Result<Checkpoint, Status> {
    let id = Uuid::try_from(reference)?;
    if let Some(result) = service.checkpoints.get(id).await {
        return result.await;
    }
    let manifest = service.read_manifest().await?;
    manifest
        .checkpoints()
        .iter()
        .find(|checkpoint| checkpoint.id == id)
        .map(|checkpoint| (id, checkpoint.manifest_id).into())
        .ok_or_else(|| Status::not_found("checkpoint not found"))
}

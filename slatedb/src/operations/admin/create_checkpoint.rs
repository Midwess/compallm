use super::{AdminService, checkpoint::check_source, wire::storage_error};
use crate::proto::{Checkpoint, CreateCheckpointRequest};
use tonic::Status;

pub(super) async fn execute(
    service: &AdminService,
    request: CreateCheckpointRequest,
) -> Result<Checkpoint, Status> {
    let (scope, options): (_, slatedb::config::CheckpointOptions) = request.try_into()?;
    service.data.ensure_open()?;
    check_source(service, options.source).await?;
    service
        .data
        .db
        .create_checkpoint(scope, &options)
        .await
        .map(Into::into)
        .map_err(storage_error)
}

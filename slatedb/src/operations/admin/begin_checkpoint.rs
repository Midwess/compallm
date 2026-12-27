use super::{AdminService, checkpoint::check_source, wire::storage_error};
use crate::proto::{CheckpointRef, CreateCheckpointRequest};
use futures_util::FutureExt;
use tonic::Status;

pub(super) async fn execute(
    service: &AdminService,
    request: CreateCheckpointRequest,
) -> Result<CheckpointRef, Status> {
    let (scope, options): (_, slatedb::config::CheckpointOptions) = request.try_into()?;
    service.data.ensure_open()?;
    let slot = service
        .checkpoints
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Status::resource_exhausted("too many pending checkpoints"))?;
    check_source(service, options.source).await?;
    let handle = service
        .data
        .db
        .begin_checkpoint(scope, &options)
        .await
        .map_err(storage_error)?;
    let id = handle.id();
    let result = async move { handle.wait().await.map(Into::into).map_err(storage_error) }
        .boxed()
        .shared();
    service.checkpoints.record(id, result.clone()).await;
    tokio::spawn(async move {
        let _result = result.await;
        drop(slot);
    });
    Ok(id.into())
}

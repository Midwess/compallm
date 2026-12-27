use super::{AdminService, wire::storage_error};
use crate::proto::FlushRequest;
use tonic::Status;

pub(super) async fn execute(service: &AdminService, request: FlushRequest) -> Result<(), Status> {
    service
        .data
        .db
        .flush_with_options(request.try_into()?)
        .await
        .map_err(storage_error)
}

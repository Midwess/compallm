use super::{AdminService, wire::storage_error};
use tonic::Status;

pub(super) async fn execute(service: &AdminService) -> Result<(), Status> {
    service
        .data
        .db
        .refresh_manifest()
        .await
        .map_err(storage_error)
}

use super::AdminService;
use crate::proto::Manifest;
use tonic::Status;

pub(super) async fn execute(service: &AdminService) -> Result<Manifest, Status> {
    service.read_manifest().await?.try_into()
}

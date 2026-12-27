use super::AdminService;
use crate::proto::DbStatus;
use tonic::Status;

pub(super) fn execute(service: &AdminService) -> Result<DbStatus, Status> {
    service.data.db.status().try_into()
}

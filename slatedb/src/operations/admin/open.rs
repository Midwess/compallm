use super::AdminService;
use tonic::Status;

pub(super) fn execute(service: &AdminService) -> Result<(), Status> {
    service.data.ensure_open()
}

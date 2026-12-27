use super::{DbService, wire};
use crate::proto::{DeleteRequest, WriteReceipt};
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: DeleteRequest,
) -> Result<WriteReceipt, Status> {
    let key = wire::key(wire::required(request.delete, "delete")?.key)?;
    service
        .db
        .delete_with_options(key, &request.options.unwrap_or_default().try_into()?)
        .await
        .map(Into::into)
        .map_err(wire::storage_error)
}

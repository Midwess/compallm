use super::{DbService, handles::closed_transaction, wire};
use crate::proto::TransactionKeysRequest;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: TransactionKeysRequest,
) -> Result<(), Status> {
    let id = wire::id(wire::required(request.transaction, "transaction")?.id)?;
    let handle = service.transaction(id).await?;
    let transaction = handle.as_ref().ok_or_else(closed_transaction)?;
    transaction
        .unmark_write(request.keys)
        .map_err(wire::storage_error)
}

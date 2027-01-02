use super::{DbService, wire};
use crate::proto::{CommitTransactionRequest, CommitTransactionResponse};
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: CommitTransactionRequest,
) -> Result<CommitTransactionResponse, Status> {
    let id = wire::id(wire::required(request.transaction, "transaction")?.id)?;
    let options = request.options.unwrap_or_default().try_into()?;
    let transaction = service.end_transaction(id).await?;
    let write = transaction
        .commit_with_options(&options)
        .await
        .map_err(wire::storage_error)?;
    Ok(CommitTransactionResponse {
        write: write.map(Into::into),
    })
}

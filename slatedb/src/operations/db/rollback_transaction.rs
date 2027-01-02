use super::{DbService, wire};
use crate::proto::TransactionRef;
use tonic::Status;

pub(super) async fn execute(service: &DbService, request: TransactionRef) -> Result<(), Status> {
    service
        .end_transaction(wire::id(request.id)?)
        .await?
        .rollback();
    Ok(())
}

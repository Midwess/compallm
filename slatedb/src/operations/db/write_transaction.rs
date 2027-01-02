use super::{DbService, handles::closed_transaction, mutation::Mutation, wire};
use crate::proto::WriteTransactionRequest;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: WriteTransactionRequest,
) -> Result<(), Status> {
    let id = wire::id(wire::required(request.transaction, "transaction")?.id)?;
    let mutations = request
        .mutations
        .into_iter()
        .map(Mutation::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    let mut handle = service.transaction(id).await?;
    let transaction = handle.as_ref().ok_or_else(closed_transaction)?;
    for mutation in mutations {
        let result = match mutation {
            Mutation::Put(key, value, options) => {
                transaction.put_bytes_with_options(key, value, &options)
            }
            Mutation::Delete(key) => transaction.delete(key),
            Mutation::Merge(key, operand, options) => {
                transaction.merge_with_options(key, operand, &options)
            }
        };
        if let Err(error) = result {
            handle.take();
            service.handles()?.transactions.remove(&id);
            let status = wire::storage_error(error);
            return Err(Status::new(
                status.code(),
                format!("{}; transaction rolled back", status.message()),
            ));
        }
    }
    Ok(())
}

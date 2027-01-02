use super::{DbService, mutation::Mutation, wire};
use crate::proto::{WriteReceipt, WriteRequest};
use slatedb::WriteBatch;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: WriteRequest,
) -> Result<WriteReceipt, Status> {
    if request.mutations.is_empty() {
        return Err(Status::invalid_argument("write must contain a mutation"));
    }
    let mut batch = WriteBatch::new();
    for mutation in request.mutations {
        match Mutation::try_from(mutation)? {
            Mutation::Put(key, value, options) => {
                batch.put_bytes_with_options(key, value, &options)
            }
            Mutation::Delete(key) => batch.delete(key),
            Mutation::Merge(key, value, options) => batch.merge_with_options(key, value, &options),
        }
    }
    service
        .db
        .write_with_options(batch, &request.options.unwrap_or_default().try_into()?)
        .await
        .map(Into::into)
        .map_err(wire::storage_error)
}

use super::{DbService, mutation::merge_parts, wire};
use crate::proto::{MergeRequest, WriteReceipt};
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: MergeRequest,
) -> Result<WriteReceipt, Status> {
    let (key, operand, options) = merge_parts(wire::required(request.merge, "merge")?)?;
    service
        .db
        .merge_with_options(
            key,
            operand,
            &options,
            &request.options.unwrap_or_default().try_into()?,
        )
        .await
        .map(Into::into)
        .map_err(wire::storage_error)
}

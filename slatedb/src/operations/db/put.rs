use super::{DbService, mutation::put_parts, wire};
use crate::proto::{PutRequest, WriteReceipt};
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: PutRequest,
) -> Result<WriteReceipt, Status> {
    let (key, value, options) = put_parts(wire::required(request.put, "put")?)?;
    service
        .db
        .put_bytes_with_options(
            key,
            value,
            &options,
            &request.options.unwrap_or_default().try_into()?,
        )
        .await
        .map(Into::into)
        .map_err(wire::storage_error)
}

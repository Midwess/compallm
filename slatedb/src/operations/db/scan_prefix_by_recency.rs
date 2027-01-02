use super::{DbService, wire};
use crate::proto::{RowEntry, ScanPrefixByRecencyRequest};
use futures_util::stream::{BoxStream, try_unfold};
use slatedb::config::ScanOptions;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: ScanPrefixByRecencyRequest,
) -> Result<BoxStream<'static, Result<RowEntry, Status>>, Status> {
    let prefix = wire::required(request.prefix, "prefix")?;
    let options = ScanOptions::try_from(request.options.unwrap_or_default())?;
    let iterator = service
        .db
        .scan_prefix_by_recency_with_options(prefix, &options)
        .await
        .map_err(wire::storage_error)?;
    Ok(Box::pin(try_unfold(iterator, |mut iterator| async move {
        let row = iterator.next_entry().await.map_err(wire::storage_error)?;
        Ok(row.map(|row| (row.into(), iterator)))
    })))
}

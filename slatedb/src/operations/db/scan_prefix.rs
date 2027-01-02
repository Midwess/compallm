use super::{
    DbService,
    read::{read_from, scan_stream},
    wire,
};
use crate::proto::{KeyValue, ScanPrefixRequest};
use futures_util::stream::BoxStream;
use slatedb::config::ScanOptions;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: ScanPrefixRequest,
) -> Result<BoxStream<'static, Result<KeyValue, Status>>, Status> {
    let prefix = wire::required(request.prefix, "prefix")?;
    let range = wire::range(request.subrange, &prefix)?;
    let options = ScanOptions::try_from(request.options.unwrap_or_default())?;
    let iterator = read_from!(
        service.read_target(request.view).await?,
        scan_prefix_with_options(prefix, range, &options)
    )?;
    Ok(scan_stream(iterator))
}

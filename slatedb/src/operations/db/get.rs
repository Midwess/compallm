use super::{DbService, read::read_from, wire};
use crate::proto::{GetRequest, GetResponse};
use slatedb::config::ReadOptions;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: GetRequest,
) -> Result<GetResponse, Status> {
    let key = wire::key(request.key)?;
    let options = ReadOptions::try_from(request.options.unwrap_or_default())?;
    let value = read_from!(
        service.read_target(request.view).await?,
        get_with_options(key, &options)
    )?;
    Ok(GetResponse { value })
}

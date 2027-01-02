use super::{DbService, read::read_from, wire};
use crate::proto::{GetKeyValueResponse, GetRequest};
use slatedb::config::ReadOptions;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: GetRequest,
) -> Result<GetKeyValueResponse, Status> {
    let key = wire::key(request.key)?;
    let options = ReadOptions::try_from(request.options.unwrap_or_default())?;
    let entry = read_from!(
        service.read_target(request.view).await?,
        get_key_value_with_options(key, &options)
    )?;
    Ok(GetKeyValueResponse {
        entry: entry.map(Into::into),
    })
}

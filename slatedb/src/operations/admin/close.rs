use super::{AdminService, wire::storage_error};
use crate::proto::CloseRequest;
use tonic::Status;

pub(super) async fn execute(service: &AdminService, request: CloseRequest) -> Result<(), Status> {
    let options = request.try_into()?;
    let mut previous = service.close_result.clone().lock_owned().await;
    if let Some(result) = &*previous {
        return result.clone();
    }
    let data = service.data.clone();
    let cache = service.cache.clone();
    // Cancelling the RPC must not interrupt the final flush and close.
    tokio::spawn(async move {
        let close = data
            .db
            .close_with_options(options)
            .await
            .map_err(storage_error);
        let cache_close = match cache {
            Some(cache) => cache.close().await.map_err(storage_error),
            None => Ok(()),
        };
        let result = close.and(data.clear_handles()).and(cache_close);
        *previous = Some(result.clone());
        result
    })
    .await
    .map_err(|_| Status::internal("SlateDB close task failed"))?
}

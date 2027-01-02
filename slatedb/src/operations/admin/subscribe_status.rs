use super::AdminService;
use crate::proto::DbStatus;
use futures_util::stream::{self, BoxStream};
use tonic::Status;

pub(super) fn execute(service: &AdminService) -> BoxStream<'static, Result<DbStatus, Status>> {
    let updates = service.data.db.subscribe();
    Box::pin(stream::try_unfold(
        Some((updates, true)),
        |state| async move {
            let Some((mut updates, first)) = state else {
                return Ok(None);
            };
            if !first && updates.changed().await.is_err() {
                return Ok(None);
            }
            let status = updates.borrow_and_update().clone();
            let next = status.close_reason.is_none().then_some((updates, false));
            Ok(Some((DbStatus::try_from(status)?, next)))
        },
    ))
}

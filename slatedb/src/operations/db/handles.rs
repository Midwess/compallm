use super::DbService;
use slatedb::{DbSnapshot, DbTransaction};
use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tonic::Status;
use uuid::Uuid;

pub(super) const MAX_OPEN_HANDLES: usize = 128;

#[derive(Default)]
pub(super) struct Handles {
    pub(super) transactions: HashMap<Uuid, Arc<Mutex<Option<DbTransaction>>>>,
    pub(super) snapshots: HashMap<Uuid, Arc<DbSnapshot>>,
}

impl DbService {
    pub(super) fn handles(&self) -> Result<MutexGuard<'_, Handles>, Status> {
        self.handles
            .lock()
            .map_err(|_| Status::internal("SlateDB handles are unavailable"))
    }

    pub(in crate::operations) fn clear_handles(&self) -> Result<(), Status> {
        *self.handles()? = Handles::default();
        Ok(())
    }

    pub(super) async fn transaction(
        &self,
        id: Uuid,
    ) -> Result<OwnedMutexGuard<Option<DbTransaction>>, Status> {
        let transaction = self
            .handles()?
            .transactions
            .get(&id)
            .cloned()
            .ok_or_else(|| Status::not_found("transaction not found"))?;
        Ok(transaction.lock_owned().await)
    }

    pub(super) async fn end_transaction(&self, id: Uuid) -> Result<DbTransaction, Status> {
        let mut transaction = self.transaction(id).await?;
        self.handles()?.transactions.remove(&id);
        transaction.take().ok_or_else(closed_transaction)
    }
}

pub(super) fn closed_transaction() -> Status {
    Status::not_found("transaction is closed")
}

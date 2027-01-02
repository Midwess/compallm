use super::AdminService;
use crate::proto::{self, Checkpoint, CheckpointRef, CreateCheckpointRequest};
use futures_util::future::{BoxFuture, Shared};
use slatedb::config::{CheckpointOptions, CheckpointScope};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Semaphore};
use tonic::Status;
use uuid::Uuid;

const MAX_PENDING_CHECKPOINTS: usize = 128;
const CHECKPOINT_RESULT_LIMIT: usize = MAX_PENDING_CHECKPOINTS * 2;
const MAX_CHECKPOINT_LIFETIME: Duration = Duration::from_secs(1000 * 366 * 24 * 60 * 60);
type CheckpointResult = Shared<BoxFuture<'static, Result<Checkpoint, Status>>>;

pub(super) struct PendingCheckpoints {
    pub(super) slots: Arc<Semaphore>,
    entries: Mutex<VecDeque<(Uuid, CheckpointResult)>>,
}

impl Default for PendingCheckpoints {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(MAX_PENDING_CHECKPOINTS)),
            entries: Mutex::default(),
        }
    }
}

impl PendingCheckpoints {
    pub(super) async fn record(&self, id: Uuid, result: CheckpointResult) {
        let mut entries = self.entries.lock().await;
        if entries.len() == CHECKPOINT_RESULT_LIMIT
            && let Some(oldest_completed) = entries
                .iter()
                .position(|(_, result)| result.peek().is_some())
        {
            entries.remove(oldest_completed);
        }
        entries.push_back((id, result));
    }

    pub(super) async fn get(&self, id: Uuid) -> Option<CheckpointResult> {
        self.entries
            .lock()
            .await
            .iter()
            .find(|(entry_id, _)| *entry_id == id)
            .map(|(_, result)| result.clone())
    }
}

impl TryFrom<CreateCheckpointRequest> for (CheckpointScope, CheckpointOptions) {
    type Error = Status;

    fn try_from(request: CreateCheckpointRequest) -> Result<Self, Status> {
        let scope = match proto::CheckpointScope::try_from(request.scope.unwrap_or_default()) {
            Ok(proto::CheckpointScope::Unspecified | proto::CheckpointScope::All) => {
                CheckpointScope::All
            }
            Ok(proto::CheckpointScope::Durable) => CheckpointScope::Durable,
            Err(_) => return Err(Status::invalid_argument("invalid checkpoint scope")),
        };
        let lifetime = request.lifetime_millis.map(Duration::from_millis);
        if lifetime.is_some_and(|lifetime| lifetime > MAX_CHECKPOINT_LIFETIME) {
            return Err(Status::invalid_argument("checkpoint lifetime is too large"));
        }
        Ok((
            scope,
            CheckpointOptions {
                lifetime,
                source: request.source.map(Uuid::try_from).transpose()?,
                name: request.name,
            },
        ))
    }
}

pub(super) async fn check_source(
    service: &AdminService,
    source: Option<Uuid>,
) -> Result<(), Status> {
    if let Some(source) = source
        && !service
            .read_manifest()
            .await?
            .checkpoints()
            .iter()
            .any(|checkpoint| checkpoint.id == source)
    {
        return Err(Status::not_found("source checkpoint not found"));
    }
    Ok(())
}

impl TryFrom<CheckpointRef> for Uuid {
    type Error = Status;

    fn try_from(reference: CheckpointRef) -> Result<Self, Status> {
        Self::parse_str(reference.id())
            .map_err(|_| Status::invalid_argument("checkpoint ID must be a UUID"))
    }
}

impl From<Uuid> for CheckpointRef {
    fn from(id: Uuid) -> Self {
        Self {
            id: Some(id.to_string()),
        }
    }
}

impl From<(Uuid, u64)> for Checkpoint {
    fn from((id, manifest_id): (Uuid, u64)) -> Self {
        Self {
            checkpoint: Some(id.into()),
            manifest_id: Some(manifest_id),
        }
    }
}

impl From<slatedb::CheckpointCreateResult> for Checkpoint {
    fn from(result: slatedb::CheckpointCreateResult) -> Self {
        (result.id, result.manifest_id).into()
    }
}

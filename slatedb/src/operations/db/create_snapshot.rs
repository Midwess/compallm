use super::{DbService, handles::MAX_OPEN_HANDLES, wire};
use crate::proto::{Snapshot, SnapshotRef};
use bytes::Bytes;
use tonic::Status;
use uuid::Uuid;

pub(super) fn execute(service: &DbService) -> Result<Snapshot, Status> {
    let mut handles = service.handles()?;
    if handles.snapshots.len() >= MAX_OPEN_HANDLES {
        return Err(Status::resource_exhausted("too many open snapshots"));
    }
    let snapshot = service.db.snapshot().map_err(wire::storage_error)?;
    let id = Uuid::new_v4();
    let sequence_number = snapshot.seq();
    handles.snapshots.insert(id, snapshot);
    Ok(Snapshot {
        snapshot: Some(SnapshotRef {
            id: Some(Bytes::copy_from_slice(id.as_bytes())),
        }),
        sequence_number: Some(sequence_number),
    })
}

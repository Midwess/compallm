use super::{DbService, handles::MAX_OPEN_HANDLES, wire};
use crate::proto::{BeginTransactionRequest, IsolationLevel, Transaction, TransactionRef};
use bytes::Bytes;
use std::sync::Arc;
use tokio::sync::Mutex;
use tonic::Status;

pub(super) async fn execute(
    service: &DbService,
    request: BeginTransactionRequest,
) -> Result<Transaction, Status> {
    let isolation = match IsolationLevel::try_from(request.isolation_level.unwrap_or_default()) {
        Ok(IsolationLevel::Unspecified) => slatedb::IsolationLevel::default(),
        Ok(IsolationLevel::Snapshot) => slatedb::IsolationLevel::Snapshot,
        Ok(IsolationLevel::SerializableSnapshot) => slatedb::IsolationLevel::SerializableSnapshot,
        Err(_) => return Err(Status::invalid_argument("invalid isolation level")),
    };
    let mut handles = service.handles()?;
    if handles.transactions.len() >= MAX_OPEN_HANDLES {
        return Err(Status::resource_exhausted("too many open transactions"));
    }
    let transaction = service.db.begin(isolation).map_err(wire::storage_error)?;
    let id = transaction.id();
    let sequence_number = transaction.seqnum();
    handles
        .transactions
        .insert(id, Arc::new(Mutex::new(Some(transaction))));
    Ok(Transaction {
        transaction: Some(TransactionRef {
            id: Some(Bytes::copy_from_slice(id.as_bytes())),
        }),
        sequence_number: Some(sequence_number),
    })
}

use super::{DbService, wire};
use crate::proto;
use futures_util::stream::{BoxStream, try_unfold};
use slatedb::{Db, DbIterator, DbSnapshot, DbTransaction};
use std::sync::Arc;
use tokio::sync::OwnedMutexGuard;
use tonic::Status;

pub(super) enum ReadTarget<'a> {
    Database(&'a Db),
    Snapshot(Arc<DbSnapshot>),
    Transaction(OwnedMutexGuard<Option<DbTransaction>>),
}

impl DbService {
    pub(super) async fn read_target(
        &self,
        view: Option<proto::ReadView>,
    ) -> Result<ReadTarget<'_>, Status> {
        use proto::read_view::Target;
        match view.and_then(|view| view.target) {
            None => Ok(ReadTarget::Database(&self.db)),
            Some(Target::Snapshot(reference)) => {
                let id = wire::id(reference.id)?;
                let snapshot = self
                    .handles()?
                    .snapshots
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| Status::not_found("snapshot not found"))?;
                Ok(ReadTarget::Snapshot(snapshot))
            }
            Some(Target::Transaction(reference)) => Ok(ReadTarget::Transaction(
                self.transaction(wire::id(reference.id)?).await?,
            )),
        }
    }
}

macro_rules! read_from {
    ($target:expr, $method:ident($($argument:expr),*)) => {
        match $target {
            super::read::ReadTarget::Database(db) => db.$method($($argument),*).await,
            super::read::ReadTarget::Snapshot(snapshot) => snapshot.$method($($argument),*).await,
            super::read::ReadTarget::Transaction(transaction) => transaction.as_ref()
                .ok_or_else(super::handles::closed_transaction)?
                .$method($($argument),*).await,
        }.map_err(super::wire::storage_error)
    };
}

pub(super) use read_from;

pub(super) fn scan_stream(
    iterator: DbIterator,
) -> BoxStream<'static, Result<proto::KeyValue, Status>> {
    Box::pin(try_unfold(iterator, |mut iterator| async move {
        let row = iterator.next().await.map_err(wire::storage_error)?;
        Ok(row.map(|row| (row.into(), iterator)))
    }))
}

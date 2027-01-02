//! Combines the database reads of requests that arrive together.
use super::RouterError;
use hero::cancellation::{CancellationToken, FutureExtension};
use sea_orm::{
    DatabaseConnection, DbErr, RuntimeErr, Value,
    sea_query::{Func, Query, SelectStatement},
};
use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

/// Keeps one batch from delaying the next one for long.
const MAX_KEYS: usize = 128;
/// Bounds how long a stuck connection can hold up the requests behind it.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

struct Waiting<K, V> {
    key: K,
    result: oneshot::Sender<Result<Option<V>, Arc<DbErr>>>,
}

/// Reads rows by key for every router in the process, with one query at a time.
///
/// A key is read at once if no query is running. Keys that arrive during a query share the next
/// one. Every read starts after its request arrived, so it sees all earlier changes.
pub(super) struct BatchReader<K, V>(mpsc::UnboundedSender<Waiting<K, V>>);

impl<K, V> Clone for BatchReader<K, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K, V> BatchReader<K, V>
where
    K: Clone + Eq + Hash + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    /// Starts the task that runs the queries. It ends when the last clone is dropped.
    ///
    /// `read` gets each key once and leaves out the keys that have no row.
    pub(super) fn spawn<F>(
        database: DatabaseConnection,
        read: impl Fn(DatabaseConnection, Vec<K>) -> F + Send + 'static,
    ) -> Self
    where
        F: Future<Output = Result<HashMap<K, V>, DbErr>> + Send,
    {
        let (sender, mut receiver) = mpsc::unbounded_channel::<Waiting<K, V>>();
        tokio::spawn(async move {
            let mut batch = Vec::with_capacity(MAX_KEYS);
            while receiver.recv_many(&mut batch, MAX_KEYS).await != 0 {
                batch.retain(|waiting| !waiting.result.is_closed());
                if batch.is_empty() {
                    continue;
                }
                let keys: HashSet<K> = batch.iter().map(|waiting| waiting.key.clone()).collect();
                let rows = read(database.clone(), keys.into_iter().collect())
                    .with_cancel(&CancellationToken::timeout(READ_TIMEOUT))
                    .await
                    .unwrap_or_else(|_| {
                        let message = "a batched read took too long".into();
                        Err(DbErr::Conn(RuntimeErr::Internal(message)))
                    })
                    .map_err(Arc::new);
                for waiting in batch.drain(..) {
                    let row = match &rows {
                        Ok(rows) => Ok(rows.get(&waiting.key).cloned()),
                        Err(error) => Err(Arc::clone(error)),
                    };
                    // The request may have ended during the query.
                    let _ = waiting.result.send(row);
                }
            }
        });
        Self(sender)
    }

    /// Returns `None` if the key has no row.
    pub(super) async fn read(&self, key: K) -> Result<Option<V>, RouterError> {
        let stopped = || RouterError::State("batched reads stopped");
        let (result, row) = oneshot::channel();
        self.0
            .send(Waiting { key, result })
            .map_err(|_| stopped())?;
        row.await
            .map_err(|_| stopped())?
            .map_err(RouterError::BatchRead)
    }
}

/// Selects one row for each position of equally long arrays, with one named column per array.
/// The SQL stays the same for every batch size, so PostgreSQL can reuse its plan.
pub(super) fn unnest(columns: impl IntoIterator<Item = (&'static str, Value)>) -> SelectStatement {
    let mut query = Query::select();
    for (name, values) in columns {
        query.expr_as(Func::cust("unnest").arg(values), name);
    }
    query
}

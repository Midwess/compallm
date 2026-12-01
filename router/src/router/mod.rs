use crate::connection::{BufferPool, Connection};
use compallm_core::model::Model;
use file_temp::Pool;
use futures_channel::oneshot;
use futures_util::{StreamExt, stream::FuturesUnordered};
use sec::tasks::uring_pool::{TypedUringPool, TypedUringPoolHandle, UringPoolBuilder};
use std::{future::Future, io, net::TcpStream, sync::Arc};

thread_local! {
    static BUFFERS: BufferPool = BufferPool::default();
}

struct ConnectionJob<C> {
    model: Arc<Model>,
    stream: TcpStream,
    context: C,
}

/// App-owned ring workers that share one bounded connection queue.
pub struct ConnectionPool<C = ()> {
    pool: TypedUringPool<ConnectionJob<C>, io::Result<()>>,
}

impl<C: Send + 'static> ConnectionPool<C> {
    pub fn new<F, Fut>(builder: UringPoolBuilder, handler: F) -> io::Result<Self>
    where
        F: Fn(Connection, C) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = io::Result<()>> + 'static,
    {
        let files = Pool::default();
        let pool = builder.build_typed(move |job: ConnectionJob<C>| {
            let connection = BUFFERS.with(|buffers| {
                Connection::new(job.model, job.stream, Some(files.clone()), buffers)
            });
            let result = connection.map(|connection| handler(connection, job.context));
            async { result?.await }
        })?;
        Ok(Self { pool })
    }
}

pub struct Router<C = ()> {
    model: Arc<Model>,
    connections: FuturesUnordered<oneshot::Receiver<io::Result<()>>>,
    pool: TypedUringPoolHandle<ConnectionJob<C>, io::Result<()>>,
}

impl<C> Router<C> {
    pub fn new(model: Model, pool: &ConnectionPool<C>) -> Self {
        Self {
            model: Arc::new(model),
            connections: FuturesUnordered::new(),
            pool: pool.pool.handle(),
        }
    }

    pub fn model(&self) -> &Model {
        &self.model
    }

    /// Waits for admission queue capacity and hands the socket to a ring worker.
    pub async fn on_connection(&mut self, stream: TcpStream, context: C) -> io::Result<()> {
        let result = self
            .pool
            .dispatch(ConnectionJob {
                model: Arc::clone(&self.model),
                stream,
                context,
            })
            .await?;
        self.connections.push(result);
        Ok(())
    }

    pub fn pending_connections(&self) -> usize {
        self.connections.len()
    }

    pub async fn join_next(&mut self) -> Option<io::Result<()>> {
        self.connections.next().await.map(|result| {
            result
                .unwrap_or_else(|_| Err(io::Error::other("connection task ended without a result")))
        })
    }
}

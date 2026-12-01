use crate::connection::{BufferPool, Connection};
use compallm_core::model::Model;
use file_temp::Pool;
use futures_channel::oneshot;
use futures_util::{StreamExt, stream::FuturesUnordered};
use midwess_uring::net::TcpStream;
use sec::{
    Orchestrator, World,
    tasks::uring_pool::{TypedUringPool, TypedUringPoolHandle, UringPoolBuilder},
};
use std::{
    future::Future,
    io,
    ops::AsyncFn,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
    sync::Arc,
};

struct ConnectionJob<C> {
    model: Arc<Model>,
    socket: OwnedFd,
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
        Self::with_worker(
            builder,
            || Ok(()),
            async move |connection, context, _: &()| handler(connection, context).await,
        )
    }

    /// Builds a SEC schedule and world once on each ring worker.
    ///
    /// Each connection handler borrows that worker's schedule and world.
    /// An initialization error prevents the pool from accepting connections.
    pub fn with_orchestrator(
        builder: UringPoolBuilder,
        initialize: impl FnOnce() -> io::Result<(Orchestrator, World)> + Clone + Send + 'static,
        handler: impl AsyncFn(Connection, C, &Orchestrator, &World) -> io::Result<()>
        + Clone
        + Send
        + 'static,
    ) -> io::Result<Self> {
        Self::with_worker(
            builder,
            initialize,
            async move |connection, context, (schedule, world): &(Orchestrator, World)| {
                handler(connection, context, schedule, world).await
            },
        )
    }

    fn with_worker<S: 'static>(
        builder: UringPoolBuilder,
        initialize: impl FnOnce() -> io::Result<S> + Clone + Send + 'static,
        handler: impl AsyncFn(Connection, C, &S) -> io::Result<()> + Clone + Send + 'static,
    ) -> io::Result<Self> {
        let files = Pool::default();
        let pool = builder.build_typed_with(move || {
            let state = initialize()?;
            let buffers = BufferPool::default();
            Ok(async move |job: ConnectionJob<C>| {
                let connection =
                    Connection::new(job.model, job.socket, Some(files.clone()), &buffers)?;
                handler(connection, job.context, &state).await
            })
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

    /// Hands a newly accepted stream to a ring worker after admission.
    ///
    /// The stream must have no outstanding I/O. The worker takes ownership of
    /// a duplicate descriptor for the same socket.
    pub async fn on_connection(&mut self, stream: TcpStream, context: C) -> io::Result<()> {
        // SAFETY: The stream owns this descriptor until the duplication completes.
        let socket = unsafe { BorrowedFd::borrow_raw(stream.as_raw_fd()) }.try_clone_to_owned()?;
        drop(stream);

        let result = self
            .pool
            .dispatch(ConnectionJob {
                model: Arc::clone(&self.model),
                socket,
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

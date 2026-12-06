use super::{
    UringPoolBuilder,
    job::{LocalJob, start_job},
    worker::Worker,
};
use crate::tasks::uring_task::UringRuntime;
use async_channel::{Receiver, Sender};
use futures_channel::oneshot;
use futures_util::{FutureExt, future::lazy};
use std::{
    future::Future,
    io,
    sync::mpsc,
    thread::{self, JoinHandle},
};

pub(super) type Job = Box<dyn FnOnce(Option<LocalJob>) -> LocalJob + Send>;
type TypedJob<I, T> = (I, oneshot::Sender<T>);

/// Owns the worker threads and controls the lifetime of their ring runtimes.
pub struct UringPool(pub(super) Pool<Job>);

/// Owns ring workers that accept inputs of one concrete type.
pub struct TypedUringPool<I, T>(pub(super) Pool<TypedJob<I, T>>);

pub(super) struct Pool<J> {
    jobs: Receiver<J>,
    sender: Sender<J>,
    workers: Vec<JoinHandle<()>>,
}

/// Submits work to a running pool.
#[derive(Clone)]
pub struct UringPoolHandle {
    jobs: Sender<Job>,
}

/// Submits typed inputs to the shared admission queue.
pub struct TypedUringPoolHandle<I, T> {
    jobs: Sender<TypedJob<I, T>>,
}

impl<I, T> Clone for TypedUringPoolHandle<I, T> {
    fn clone(&self) -> Self {
        Self {
            jobs: self.jobs.clone(),
        }
    }
}

impl UringPool {
    pub fn new() -> io::Result<Self> {
        UringPoolBuilder::new().build()
    }

    pub fn handle(&self) -> UringPoolHandle {
        UringPoolHandle {
            jobs: self.0.sender.clone(),
        }
    }
}

impl<I, T> TypedUringPool<I, T> {
    pub fn handle(&self) -> TypedUringPoolHandle<I, T> {
        TypedUringPoolHandle {
            jobs: self.0.sender.clone(),
        }
    }
}

impl<J: Send + 'static> Pool<J> {
    pub(super) fn start<Start>(
        count: usize,
        queue_capacity: usize,
        max_in_flight: usize,
        start_worker: impl FnOnce() -> io::Result<Start> + Clone + Send + 'static,
    ) -> io::Result<Self>
    where
        Start: Fn(J, Option<LocalJob>) -> LocalJob,
    {
        let (sender, jobs) = async_channel::bounded(queue_capacity);
        let mut pool = Self {
            jobs,
            sender,
            workers: Vec::new(),
        };
        for index in 0..count {
            let jobs = pool.jobs.clone();
            let shutdown = pool.sender.clone();
            let start_worker = start_worker.clone();
            let (started, ready) = mpsc::sync_channel(1);
            let worker = thread::Builder::new()
                .name(format!("SEC ring ({index})"))
                .spawn(move || match UringRuntime::new(&tokio_uring::builder()) {
                    Ok(runtime) => runtime.block_on(async move {
                        let worker = Worker::new(max_in_flight)
                            .and_then(|worker| Ok((worker, start_worker()?)));
                        match worker {
                            Ok((worker, start)) => {
                                if started.send(Ok(())).is_ok() {
                                    worker.run(jobs, &shutdown, start).await;
                                }
                            }
                            Err(error) => {
                                let _ = started.send(Err(error));
                            }
                        }
                    }),
                    Err(error) => {
                        let _ = started.send(Err(error));
                    }
                })?;
            pool.workers.push(worker);
            ready
                .recv()
                .map_err(|_| io::Error::other("ring worker exited during startup"))??;
        }
        Ok(pool)
    }
}

impl UringPoolHandle {
    /// Waits for a queue slot and submits a factory to a ring worker.
    ///
    /// The factory constructs and runs its future on the selected worker. The
    /// future may hold thread-local state and its result crosses back to the caller.
    /// Dropping the result receiver requests cancellation.
    pub async fn dispatch<F, Fut, T>(&self, factory: F) -> io::Result<oneshot::Receiver<T>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
        T: Send + 'static,
    {
        let (reply, result) = oneshot::channel();
        let job: Job =
            Box::new(move |slot| start_job(slot, reply, lazy(move |_| factory()).flatten()));
        submit(&self.jobs, job).await?;
        Ok(result)
    }
}

impl<I, T> TypedUringPoolHandle<I, T> {
    /// Waits for a queue slot and returns a receiver for the handler's result.
    ///
    /// Dropping the receiver requests cancellation.
    pub async fn dispatch(&self, input: I) -> io::Result<oneshot::Receiver<T>> {
        let (reply, result) = oneshot::channel();
        submit(&self.jobs, (input, reply)).await?;
        Ok(result)
    }
}

async fn submit<J>(jobs: &Sender<J>, job: J) -> io::Result<()> {
    jobs.send(job)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "ring pool closed"))
}

impl<J> Drop for Pool<J> {
    fn drop(&mut self) {
        self.jobs.close();
        while self.jobs.try_recv().is_ok() {}

        let current = thread::current().id();
        if self
            .workers
            .iter()
            .any(|worker| worker.thread().id() == current)
        {
            return;
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

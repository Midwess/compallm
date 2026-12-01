use super::{Task, ThreadPoolBuildError, ThreadPoolBuilder};
use compallm_utils::rayon_ext::spawn_async_on;
use std::sync::Arc;

/// A shared pool of worker threads for synchronous CPU jobs.
#[derive(Clone)]
pub struct ThreadPool {
    workers: Arc<rayon::ThreadPool>,
}

impl ThreadPool {
    pub fn new() -> Result<Self, ThreadPoolBuildError> {
        ThreadPoolBuilder::new().build()
    }

    pub(super) fn from_rayon(workers: rayon::ThreadPool) -> Self {
        Self {
            workers: Arc::new(workers),
        }
    }

    pub fn thread_num(&self) -> usize {
        self.workers.current_num_threads()
    }

    /// Schedules a closure and returns an awaitable handle to its result.
    ///
    /// Dropping the handle cancels queued work. A closure already running finishes.
    pub fn spawn_compute<F, T>(&self, work: F) -> Task<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        spawn_async_on(Arc::clone(&self.workers), work)
    }

    /// Schedules CPU work through [Self::spawn_compute].
    pub fn spawn<F, T>(&self, work: F) -> Task<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.spawn_compute(work)
    }
}

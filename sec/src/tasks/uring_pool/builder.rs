use super::{TypedUringPool, UringPool, pool::Pool};
use futures_util::{FutureExt, future::lazy};
use std::{future::Future, io, rc::Rc, thread};

/// Configures the ring workers and the limits on queued and active jobs.
#[must_use]
pub struct UringPoolBuilder {
    num_threads: usize,
    queue_capacity: usize,
    max_in_flight_per_worker: usize,
}

impl Default for UringPoolBuilder {
    fn default() -> Self {
        Self {
            num_threads: thread::available_parallelism().map_or(1, usize::from),
            queue_capacity: 256,
            max_in_flight_per_worker: 64,
        }
    }
}

impl UringPoolBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn num_threads(mut self, count: usize) -> Self {
        self.num_threads = count;
        self
    }

    pub fn queue_capacity(mut self, capacity: usize) -> Self {
        self.queue_capacity = capacity;
        self
    }

    pub fn max_in_flight_per_worker(mut self, limit: usize) -> Self {
        self.max_in_flight_per_worker = limit;
        self
    }

    pub fn build(self) -> io::Result<UringPool> {
        self.start(|| |job: super::pool::Job, slot| job(slot))
            .map(UringPool)
    }

    /// Registers a handler once and queues each input inline with its reply sender.
    pub fn build_typed<I, F, Fut, T>(self, handler: F) -> io::Result<TypedUringPool<I, T>>
    where
        I: Send + 'static,
        F: Fn(I) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = T> + 'static,
        T: Send + 'static,
    {
        self.start(move || {
            let handler = Rc::new(handler);
            move |(input, reply), slot| {
                let handler = Rc::clone(&handler);
                super::job::start_job(slot, reply, lazy(move |_| handler(input)).flatten())
            }
        })
        .map(TypedUringPool)
    }

    fn start<J, Start>(
        self,
        start_worker: impl FnOnce() -> Start + Clone + Send + 'static,
    ) -> io::Result<Pool<J>>
    where
        J: Send + 'static,
        Start: Fn(J, Option<super::job::LocalJob>) -> super::job::LocalJob,
    {
        if self.num_threads == 0 || self.queue_capacity == 0 || self.max_in_flight_per_worker == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ring pool worker count and capacities must be positive",
            ));
        }
        Pool::start(
            self.num_threads,
            self.queue_capacity,
            self.max_in_flight_per_worker,
            start_worker,
        )
    }
}

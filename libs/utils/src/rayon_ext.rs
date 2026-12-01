use async_task::Runnable;
pub use async_task::Task as RayonTask;
use std::sync::Arc;

/// Schedules work on Rayon's global pool and returns its result when awaited.
///
/// Dropping the task cancels queued work. A closure already running finishes.
/// Awaiting the task propagates a panic from the closure.
pub fn spawn_async<F, T>(work: F) -> RayonTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    schedule(work, |runnable| {
        rayon::spawn(move || {
            runnable.run();
        });
    })
}

/// Schedules work on the supplied Rayon pool and returns its result when awaited.
pub fn spawn_async_on<F, T>(pool: Arc<rayon::ThreadPool>, work: F) -> RayonTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    schedule(work, move |runnable| {
        pool.spawn(move || {
            runnable.run();
        });
    })
}

fn schedule<F, T>(work: F, submit: impl Fn(Runnable) + Send + Sync + 'static) -> RayonTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let (runnable, task) = async_task::Builder::new()
        .propagate_panic(true)
        .spawn(|()| async move { work() }, submit);
    runnable.schedule();
    task
}

use futures_util::FutureExt;
use hero::cancellation::{CancellationToken, FutureExtension};
use sec::tasks::{Task, task_pool::TaskPoolBuilder};
use std::{future::pending, panic::AssertUnwindSafe, thread, time::Duration};
use tokio::sync::oneshot;

#[tokio::test]
async fn one_worker_can_drive_multiple_pending_futures() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = TaskPoolBuilder::new()
            .num_threads(1)
            .thread_name("test async".into())
            .stack_size(2 * 1024 * 1024)
            .build()?;
        let shared = pool.clone();
        drop(pool);
        assert_eq!(shared.thread_num(), 1);
        let caller = thread::current().id();
        let (started, ready) = oneshot::channel();
        let (release, wait) = oneshot::channel();

        let first: Task<_> = shared.spawn_async(async move {
            let worker = thread::current();
            started.send(()).unwrap();
            let value = wait.await.unwrap();
            assert_eq!(worker.id(), thread::current().id());
            (worker, value)
        });
        ready.await?;

        let (second_started, second_ready) = oneshot::channel();
        let (release_second, wait_second) = oneshot::channel();
        let second: Task<_> = shared.spawn_async(async move {
            second_started.send(()).unwrap();
            wait_second.await.unwrap();
            release.send(42).unwrap();
            thread::current().id()
        });
        second_ready.await?;
        release_second.send(()).unwrap();

        let second_worker = second.await;
        let (worker, value) = first.await;
        assert_ne!(worker.id(), caller);
        assert_eq!(worker.id(), second_worker);
        assert_eq!(worker.name(), Some("test async (0)"));
        assert_eq!(value, 42);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("async worker deadline")
}

#[tokio::test]
async fn last_pool_handle_cancels_pending_tasks() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = TaskPoolBuilder::new().num_threads(1).build()?;
        let shared = pool.clone();
        let (started, ready) = oneshot::channel();
        let task = pool.spawn_async(async move {
            started.send(()).unwrap();
            pending::<()>().await;
        });
        ready.await?;
        drop(pool);
        assert!(!task.is_finished());
        drop(shared);
        assert!(task.is_finished());
        assert_eq!(task.fallible().await, None);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("async shutdown deadline")
}

#[tokio::test]
async fn dropping_the_last_pool_handle_on_a_worker_allows_shutdown() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = TaskPoolBuilder::new().num_threads(2).build()?;
        let (started, ready) = oneshot::channel();
        let task = pool.spawn_async(async move {
            started.send(()).unwrap();
            pending::<()>().await;
        });
        ready.await?;

        let last_handle = pool.clone();
        let (release, wait) = oneshot::channel();
        let shutdown = pool.spawn_async(async move {
            wait.await.unwrap();
            drop(last_handle);
            42
        });
        drop(pool);
        release.send(()).unwrap();
        assert_eq!(shutdown.await, 42);
        assert_eq!(task.fallible().await, None);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("worker shutdown deadline")
}

#[tokio::test]
async fn a_panicking_task_leaves_the_worker_available() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    let pool = TaskPoolBuilder::new().num_threads(1).build()?;
    let task: Task<()> = pool.spawn_async(async {
        panic!("task panic");
    });
    let panic = AssertUnwindSafe(task)
        .catch_unwind()
        .with_cancel(&deadline)
        .await
        .expect("panicking task deadline");
    assert!(panic.is_err());

    let next = pool
        .spawn_async(async { 42 })
        .with_cancel(&deadline)
        .await
        .expect("next task deadline");
    assert_eq!(next, 42);
    Ok(())
}

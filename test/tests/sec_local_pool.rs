use hero::cancellation::{CancellationToken, FutureExtension};
use sec::tasks::local_pool::LocalPoolBuilder;
use std::{
    future::{Future, poll_fn},
    io,
    pin::pin,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::oneshot,
};

#[test]
fn initialization_failure_shuts_down_started_local_workers() {
    struct WorkerState(Arc<AtomicUsize>);

    impl Drop for WorkerState {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let initializations = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let pool = LocalPoolBuilder::new().num_threads(2).build_typed_with({
        let initializations = Arc::clone(&initializations);
        let dropped = Arc::clone(&dropped);
        move || {
            if initializations.fetch_add(1, Ordering::Relaxed) != 0 {
                return Err(io::Error::from(io::ErrorKind::InvalidInput));
            }

            drop(tokio::task::spawn_local(async {}));
            let worker = Rc::new(WorkerState(dropped));
            Ok(async move |()| Rc::strong_count(&worker))
        }
    });

    assert!(matches!(pool, Err(error) if error.kind() == io::ErrorKind::InvalidInput));
    assert_eq!(initializations.load(Ordering::Relaxed), 2);
    assert_eq!(dropped.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_panicking_local_job_releases_its_slot() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = LocalPoolBuilder::new()
            .num_threads(1)
            .max_in_flight_per_worker(1)
            .build()?;
        let handle = pool.handle();
        let result = handle
            .dispatch(|| async {
                panic!("test local job panic");
            })
            .await?;
        let result: Result<(), _> = result.await;
        assert!(result.is_err());
        assert_eq!(handle.dispatch(|| async { 42 }).await?.await?, 42);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("local worker recovery deadline")
}

#[tokio::test]
async fn a_local_worker_runs_other_jobs_during_pending_io() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = LocalPoolBuilder::new()
            .num_threads(1)
            .max_in_flight_per_worker(2)
            .build()?;
        let handle = pool.handle();
        let caller = thread::current().id();
        let (reader, writer) = std::os::unix::net::UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let (waiting, ready) = oneshot::channel();
        let read = handle
            .dispatch(move || {
                let local = Rc::new(thread::current().id());
                async move {
                    let mut reader = UnixStream::from_std(reader)?;
                    let mut read = pin!(reader.read_u8());
                    assert!(futures_util::poll!(read.as_mut()).is_pending());
                    waiting.send(()).unwrap();
                    assert_eq!(read.await?, 42);
                    assert_eq!(*local, thread::current().id());
                    Ok::<_, io::Error>(*local)
                }
            })
            .await?;
        ready.await?;
        let write = handle
            .dispatch(move || async move {
                UnixStream::from_std(writer)?.write_all(&[42]).await?;
                Ok::<_, io::Error>(thread::current().id())
            })
            .await?;
        let worker = read.await??;
        assert_ne!(worker, caller);
        assert_eq!(worker, write.await??);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("local pool I/O deadline")
}

#[tokio::test]
async fn local_workers_admit_at_capacity_and_apply_backpressure() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = LocalPoolBuilder::new()
            .num_threads(2)
            .max_in_flight_per_worker(1)
            .queue_capacity(1)
            .build()?;
        let handle = pool.handle();
        let (first_started, first_ready) = oneshot::channel();
        let (second_started, second_ready) = oneshot::channel();
        let (release_second, wait_second) = oneshot::channel();
        let first = handle
            .dispatch(move || async move {
                first_started.send(thread::current().id()).unwrap();
                std::future::pending::<()>().await;
            })
            .await?;
        let first_worker = first_ready.await?;
        let second = handle
            .dispatch(move || async move {
                second_started.send(thread::current().id()).unwrap();
                wait_second.await.unwrap();
            })
            .await?;
        let second_worker = second_ready.await?;
        assert_ne!(first_worker, second_worker);

        let queued = handle.dispatch(|| async { thread::current().id() }).await?;
        let mut blocked = pin!(handle.dispatch(|| async { thread::current().id() }));
        assert!(futures_util::poll!(blocked.as_mut()).is_pending());
        release_second.send(()).unwrap();

        second.await?;
        assert_eq!(queued.await?, second_worker);
        assert_eq!(blocked.await?.await?, second_worker);
        drop(first);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("local pool admission deadline")
}

#[tokio::test]
async fn one_worker_drains_queued_jobs_across_admission_batches() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        const ACTIVE: usize = 70;
        const QUEUED: usize = 48;
        let pool = LocalPoolBuilder::new()
            .num_threads(1)
            .max_in_flight_per_worker(ACTIVE)
            .queue_capacity(QUEUED)
            .build()?;
        let handle = pool.handle();
        let (release, wait) = tokio::sync::watch::channel(());
        let mut running = Vec::with_capacity(ACTIVE);
        for _ in 0..ACTIVE {
            let mut wait = wait.clone();
            let (started, ready) = oneshot::channel();
            running.push(
                handle
                    .dispatch(move || async move {
                        started.send(()).unwrap();
                        wait.changed().await.unwrap();
                    })
                    .await?,
            );
            ready.await?;
        }

        let mut queued = Vec::with_capacity(QUEUED);
        for value in 0..QUEUED {
            queued.push(handle.dispatch(move || async move { value }).await?);
        }
        release.send(())?;
        for result in running {
            result.await?;
        }
        for (value, result) in queued.into_iter().enumerate() {
            assert_eq!(result.await?, value);
        }
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("local pool batch deadline")
}

#[tokio::test]
async fn an_admission_does_not_repoll_an_unrelated_pending_job() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = LocalPoolBuilder::new().num_threads(1).build()?;
        let handle = pool.handle();
        let polls = Arc::new(AtomicUsize::new(0));
        let job_polls = Arc::clone(&polls);
        let (started, ready) = oneshot::channel();
        let (release, wait) = oneshot::channel();
        let pending = handle
            .dispatch(move || async move {
                let mut started = Some(started);
                let mut wait = pin!(wait);
                poll_fn(|cx| {
                    job_polls.fetch_add(1, Ordering::Relaxed);
                    if let Some(started) = started.take() {
                        started.send(()).unwrap();
                    }
                    wait.as_mut().poll(cx)
                })
                .await
            })
            .await?;
        ready.await?;

        assert_eq!(handle.dispatch(|| async { 42 }).await?.await?, 42);
        assert_eq!(polls.load(Ordering::Relaxed), 1);
        release.send(()).unwrap();
        pending.await??;
        assert_eq!(polls.load(Ordering::Relaxed), 2);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("selective polling deadline")
}

#[tokio::test]
async fn cancellation_reclaims_capacity_and_shutdown_cancels_all_jobs() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let pool = LocalPoolBuilder::new()
            .num_threads(1)
            .max_in_flight_per_worker(1)
            .queue_capacity(1)
            .build()?;
        let handle = pool.handle();
        let (started, ready) = oneshot::channel();
        let first = handle
            .dispatch(move || async {
                started.send(()).unwrap();
                std::future::pending::<()>().await;
            })
            .await?;
        ready.await?;
        drop(first);

        let (reader, _peer) = std::os::unix::net::UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        let (started, ready) = oneshot::channel();
        let active = handle
            .dispatch(move || async move {
                let mut reader = UnixStream::from_std(reader)?;
                let mut read = pin!(reader.read_u8());
                assert!(futures_util::poll!(read.as_mut()).is_pending());
                started.send(()).unwrap();
                read.await
            })
            .await?;
        ready.await?;
        let queued = handle.dispatch(|| async { 42 }).await?;
        let mut blocked = pin!(handle.dispatch(|| async { 43 }));
        assert!(futures_util::poll!(blocked.as_mut()).is_pending());
        drop(pool);

        assert!(active.await.is_err());
        assert!(queued.await.is_err());
        assert_eq!(blocked.await.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("local pool shutdown deadline")
}

#[tokio::test]
async fn typed_admission_skips_a_cancelled_input_before_calling_its_handler() -> anyhow::Result<()>
{
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let calls = Arc::new(AtomicUsize::new(0));
        let worker_calls = Arc::clone(&calls);
        let pool = LocalPoolBuilder::new()
            .num_threads(1)
            .max_in_flight_per_worker(1)
            .build_typed(move |wait: Option<oneshot::Receiver<()>>| {
                worker_calls.fetch_add(1, Ordering::Relaxed);
                async move {
                    if let Some(wait) = wait {
                        wait.await.unwrap();
                    }
                }
            })?;
        let handle = pool.handle();
        let (release, wait) = oneshot::channel();
        let active = handle.dispatch(Some(wait)).await?;
        drop(handle.dispatch(None).await?);
        release.send(()).unwrap();
        active.await?;
        handle.dispatch(None).await?.await?;

        assert_eq!(calls.load(Ordering::Relaxed), 2);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("typed cancellation deadline")
}

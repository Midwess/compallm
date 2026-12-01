#![cfg(target_os = "linux")]

use hero::cancellation::{CancellationToken, FutureExtension};
use midwess_uring::net::UnixStream;
use sec::tasks::{
    Task,
    uring_task::{UringRuntime, spawn_uring},
};
use std::{cell::Cell, io, os::unix::net, pin::pin, rc::Rc, thread, time::Duration};
use tokio::sync::oneshot;

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn local_tasks_share_state_while_one_waits_for_ring_io() -> anyhow::Result<()> {
    let mut runtime = UringRuntime::new()?;
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    let owner = thread::current().id();
    let state = Rc::new(Cell::new(0));
    let read_state = Rc::clone(&state);
    let write_state = Rc::clone(&state);
    let (reader, writer) = net::UnixStream::pair()?;
    let (waiting, ready) = oneshot::channel();

    runtime
        .block_on(
            async {
                let read: Task<_> = spawn_uring(async move {
                    assert_eq!(thread::current().id(), owner);
                    let reader = UnixStream::from_std(reader);
                    let mut read = pin!(reader.read(vec![0; 1]));
                    assert!(futures_util::poll!(read.as_mut()).is_pending());
                    read_state.set(1);
                    waiting.send(()).unwrap();

                    let (n, bytes) = read.await;
                    assert_eq!(n?, 1);
                    assert_eq!(bytes, [42]);
                    assert_eq!(thread::current().id(), owner);
                    assert_eq!(read_state.get(), 2);
                    read_state.set(3);
                    Ok::<_, io::Error>(read_state)
                });
                let write: Task<_> = spawn_uring(async move {
                    ready.await.unwrap();
                    assert_eq!(thread::current().id(), owner);
                    assert_eq!(write_state.get(), 1);
                    write_state.set(2);
                    UnixStream::from_std(writer).write_all(vec![42]).await.0?;
                    Ok::<_, io::Error>(write_state)
                });

                assert!(Rc::ptr_eq(&read.await?, &state));
                assert!(Rc::ptr_eq(&write.await?, &state));
                assert_eq!(state.get(), 3);
                Ok(())
            }
            .with_cancel(&deadline),
        )
        .expect("ring I/O deadline")
}

#[tokio::test]
async fn detached_ring_task_resumes_when_the_runtime_is_driven_again() -> anyhow::Result<()> {
    let mut runtime = UringRuntime::new()?;
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    let (started, ready) = oneshot::channel();
    let (release, wait) = oneshot::channel();
    let (complete, result) = oneshot::channel();

    runtime
        .run(async {
            spawn_uring(async move {
                started.send(()).unwrap();
                wait.await.unwrap();
                complete.send(42).unwrap();
            })
            .detach();
            ready.await
        })
        .with_cancel(&deadline)
        .await
        .expect("ring task startup deadline")?;
    release.send(()).unwrap();

    let result = runtime
        .run(result)
        .with_cancel(&deadline)
        .await
        .expect("ring task deadline")?;
    assert_eq!(result, 42);
    Ok(())
}

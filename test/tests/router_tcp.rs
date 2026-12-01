use compallm_core::{
    model::Model,
    provider::{ModelLimits, ServiceKind},
};
use futures_util::io::AsyncReadExt as FuturesReadExt;
use hero::cancellation::{CancellationToken, FutureExtension};
use midwess_uring::net::TcpListener;
use router::{Connection, ConnectionPool, Router};
use sec::{
    Components, Orchestrator, Res, World, orchestrator,
    tasks::{uring_pool::UringPoolBuilder, uring_task::UringRuntime},
};
use std::{
    future::{Future, poll_fn},
    io,
    net::SocketAddr,
    pin::pin,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::Poll,
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

fn model() -> Model {
    Model {
        id: 1,
        organization_id: 10,
        name: "general-chat".into(),
        service_kind: ServiceKind::Llm,
        enabled: true,
        text: Default::default(),
        vision: Default::default(),
        pdf: Default::default(),
        audio: Default::default(),
        video: Default::default(),
        image_generation: Default::default(),
        tools: Default::default(),
        structured_output: Default::default(),
        search: Default::default(),
        limits: ModelLimits::default(),
        billing: None,
    }
}

#[tokio::test]
async fn router_hands_off_the_unread_tcp_stream() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    UringRuntime::new()?.run(async {
        let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
        let mut client = TcpStream::connect(listener.local_addr()?).await?;
        let peer_addr = client.local_addr()?;
        let (stream, _) = listener.accept().await?;
        let payload: Vec<_> = (0..400 * 1024).map(|index| (index % 251) as u8).collect();
        let expected = payload.clone();
        let caller = thread::current().id();

        let pool = ConnectionPool::new(
            UringPoolBuilder::new().num_threads(1),
            move |mut connection: Connection, (peer_addr, expected): (SocketAddr, Vec<u8>)| async move {
                let worker = Rc::new(thread::current().id());
                assert_ne!(*worker, caller);
                assert_eq!(connection.peer_addr(), peer_addr);
                assert_eq!(connection.model().id, 1);
                let mut received = vec![0; expected.len()];
                FuturesReadExt::read_exact(&mut connection, &mut received).await?;
                assert_eq!(received, expected);
                connection.flush_retention().await?;
                assert_eq!(*worker, thread::current().id());
                connection.into_stream()?.write_all(&b"received"[..]).await.0
            },
        )?;
        let mut router = Router::new(model(), &pool);
        router
            .on_connection(stream, (peer_addr, expected))
            .await?;

        let mut reply = [0; 8];
        let exchange = async {
            client.write_all(&payload).await?;
            client.read_exact(&mut reply).await
        };
        let (result, read) = tokio::join!(router.join_next(), exchange);
        result.expect("tracked connection")?;
        read?;
        assert_eq!(&reply, b"received");
        assert!(router.join_next().await.is_none());
        assert_eq!(router.pending_connections(), 0);
        Ok(())
    })
    .with_cancel(&deadline)
    .await
    .expect("connection deadline")
}

#[tokio::test]
async fn metadata_reads_preserve_the_stream() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    UringRuntime::new()?
        .run(async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let mut client = TcpStream::connect(listener.local_addr()?).await?;
            let (stream, _) = listener.accept().await?;
            let (target_read, ready) = tokio::sync::oneshot::channel();
            const LINE: &[u8] = b"POST /v1/chat?stream=true HTTP/1.1\r\n";
            const REST: &[u8] = b"X-Tag: one\r\nX-Tag: \xff\r\nContent-Length: 4\r\n\r\nbody";
            let pool = ConnectionPool::new(
                UringPoolBuilder::new().num_threads(1),
                |mut connection, target_read: tokio::sync::oneshot::Sender<()>| async move {
                    assert!(connection.url().is_none());
                    assert!(connection.header().is_none());
                    assert_eq!(connection.read_url().await?, "/v1/chat?stream=true");
                    assert_eq!(connection.url(), Some("/v1/chat?stream=true"));
                    assert!(connection.header().is_none());
                    target_read.send(()).expect("client waiting for the target");

                    let header = connection.read_header().await?;
                    assert_eq!(header.method(), "POST");
                    assert_eq!(header.version(), 1);
                    let mut fields = header.fields();
                    assert_eq!(fields.next(), Some(("X-Tag", &b"one"[..])));
                    assert_eq!(fields.next(), Some(("X-Tag", &b"\xff"[..])));
                    drop(fields);

                    let mut payload = [0; LINE.len() + REST.len()];
                    FuturesReadExt::read_exact(&mut connection, &mut payload).await?;
                    assert_eq!(&payload[..LINE.len()], LINE);
                    assert_eq!(&payload[LINE.len()..], REST);
                    let cached = &connection;
                    assert_eq!(cached.url(), Some("/v1/chat?stream=true"));
                    assert_eq!(cached.header().map(|header| header.fields().len()), Some(3));
                    Ok(())
                },
            )?;
            let mut router = Router::new(model(), &pool);
            router.on_connection(stream, target_read).await?;
            let send = async {
                client.write_all(&LINE[..10]).await?;
                client.write_all(&LINE[10..]).await?;
                ready.await?;
                client.write_all(REST).await?;
                Ok::<(), anyhow::Error>(())
            };
            let (result, sent) = tokio::join!(router.join_next(), send);
            result.expect("tracked connection")?;
            sent
        })
        .with_cancel(&deadline)
        .await
        .expect("connection deadline")
}

#[tokio::test]
async fn dropping_router_aborts_active_connection() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    UringRuntime::new()?.run(async {
        let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
        let mut client = TcpStream::connect(listener.local_addr()?).await?;
        let (stream, _) = listener.accept().await?;
        let (started, ready) = tokio::sync::oneshot::channel();

        let pool = ConnectionPool::new(
            UringPoolBuilder::new().num_threads(1),
            |mut connection, started: tokio::sync::oneshot::Sender<()>| async move {
                let mut buffer = [0];
                let mut read = pin!(FuturesReadExt::read_exact(&mut connection, &mut buffer));
                poll_fn(|cx| {
                    assert!(read.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
                started.send(()).expect("test is waiting for the handler");
                read.await
            },
        )?;
        let mut router = Router::new(model(), &pool);
        router.on_connection(stream, started).await?;
        tokio::select! {
            result = ready => result?,
            _ = router.join_next() => panic!("connection finished before the router was dropped"),
        }
        drop(router);

        assert_eq!(client.read(&mut [0]).await?, 0);
        Ok(())
    })
    .with_cancel(&deadline)
    .await
    .expect("connection deadline")
}

#[tokio::test]
async fn resuming_a_pending_read_with_a_smaller_buffer_preserves_bytes() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    UringRuntime::new()?
        .run(async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let mut client = TcpStream::connect(listener.local_addr()?).await?;
            let (stream, _) = listener.accept().await?;
            let (pending, ready) = tokio::sync::oneshot::channel();

            let pool = ConnectionPool::new(
                UringPoolBuilder::new().num_threads(1),
                |mut connection, pending: tokio::sync::oneshot::Sender<()>| async move {
                    {
                        let mut buffer = [0; 16];
                        let mut read = pin!(FuturesReadExt::read(&mut connection, &mut buffer));
                        poll_fn(|cx| {
                            assert!(read.as_mut().poll(cx).is_pending());
                            Poll::Ready(())
                        })
                        .await;
                    }
                    pending.send(()).expect("client waiting for the read");
                    for expected in b"hello" {
                        let mut byte = [0];
                        FuturesReadExt::read_exact(&mut connection, &mut byte).await?;
                        assert_eq!(byte, [*expected]);
                    }
                    connection.into_stream()?.write_all(&b"ok"[..]).await.0
                },
            )?;
            let mut router = Router::new(model(), &pool);
            router.on_connection(stream, pending).await?;
            ready.await?;
            client.write_all(b"hello").await?;
            let mut reply = [0; 2];
            client.read_exact(&mut reply).await?;
            assert_eq!(&reply, b"ok");
            router.join_next().await.expect("tracked connection")?;
            Ok(())
        })
        .with_cancel(&deadline)
        .await
        .expect("connection deadline")
}

#[tokio::test]
async fn a_short_connection_finishes_while_another_waits_on_the_same_ring() -> anyhow::Result<()> {
    async fn verify_worker(worker: Res<'_, Rc<thread::ThreadId>>) -> io::Result<()> {
        assert_eq!(**worker, thread::current().id());
        Ok(())
    }

    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    UringRuntime::new()?
        .run(async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let mut slow = TcpStream::connect(listener.local_addr()?).await?;
            let (slow_stream, _) = listener.accept().await?;
            let mut fast = TcpStream::connect(listener.local_addr()?).await?;
            let (fast_stream, _) = listener.accept().await?;
            let (started, ready) = tokio::sync::oneshot::channel();
            let initializations = Arc::new(AtomicUsize::new(0));
            let pool = ConnectionPool::with_orchestrator(
                UringPoolBuilder::new()
                    .num_threads(1)
                    .max_in_flight_per_worker(2),
                {
                    let initializations = Arc::clone(&initializations);
                    move || {
                        initializations.fetch_add(1, Ordering::Relaxed);
                        let mut world = World::default();
                        world.insert_resource(Rc::new(thread::current().id()));
                        let schedule = Orchestrator::new(orchestrator! {
                            on router::ConnectionEvent::Connected { async verify_worker; }
                        })?;
                        Ok((schedule, world))
                    }
                },
                async |mut connection,
                       started: Option<tokio::sync::oneshot::Sender<thread::ThreadId>>,
                       schedule: &Orchestrator,
                       world: &World| {
                    let worker = thread::current().id();
                    if let Some(started) = started {
                        started.send(worker).unwrap();
                    }
                    let mut byte = [0];
                    FuturesReadExt::read_exact(&mut connection, &mut byte).await?;
                    schedule
                        .dispatch(
                            &router::ConnectionEvent::Connected,
                            &mut Components::default(),
                            world,
                        )
                        .await?;
                    connection.into_stream()?.write_all(byte.to_vec()).await.0
                },
            )?;
            assert_eq!(initializations.load(Ordering::Relaxed), 1);
            let mut router = Router::new(model(), &pool);
            router.on_connection(slow_stream, Some(started)).await?;
            assert_ne!(ready.await?, thread::current().id());
            router.on_connection(fast_stream, None).await?;
            fast.write_all(&[42]).await?;
            let mut byte = [0];
            fast.read_exact(&mut byte).await?;
            assert_eq!(byte, [42]);
            router.join_next().await.expect("fast connection")?;
            assert_eq!(router.pending_connections(), 1);

            slow.write_all(&[7]).await?;
            slow.read_exact(&mut byte).await?;
            assert_eq!(byte, [7]);
            router.join_next().await.expect("slow connection")?;
            assert_eq!(initializations.load(Ordering::Relaxed), 1);
            Ok(())
        })
        .with_cancel(&deadline)
        .await
        .expect("concurrent connection deadline")
}

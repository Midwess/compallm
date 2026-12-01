use compallm_core::{
    model::Model,
    provider::{ModelLimits, ServiceKind},
};
use futures_util::io::AsyncReadExt as FuturesReadExt;
use hero::cancellation::{CancellationToken, FutureExtension};
use router::{Connection, ConnectionPool, Router};
use sec::tasks::uring_pool::UringPoolBuilder;
use std::{net::SocketAddr, rc::Rc, thread, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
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
    async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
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
                futures_util::io::AsyncWriteExt::write_all(
                    &mut connection.into_stream()?,
                    b"received",
                )
                .await
            },
        )?;
        let mut router = Router::new(model(), &pool);
        router
            .on_connection(stream.into_std()?, (peer_addr, expected))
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
    }
    .with_cancel(&deadline)
    .await
    .expect("connection deadline")
}

#[tokio::test]
async fn metadata_reads_preserve_the_stream() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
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
        router
            .on_connection(stream.into_std()?, target_read)
            .await?;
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
    }
    .with_cancel(&deadline)
    .await
    .expect("connection deadline")
}

#[tokio::test]
async fn dropping_router_aborts_active_connection() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut client = TcpStream::connect(listener.local_addr()?).await?;
        let (stream, _) = listener.accept().await?;
        let (started, ready) = tokio::sync::oneshot::channel();

        let pool = ConnectionPool::new(
            UringPoolBuilder::new().num_threads(1),
            |mut connection, started: tokio::sync::oneshot::Sender<()>| async move {
                started.send(()).expect("test is waiting for the handler");
                FuturesReadExt::read_exact(&mut connection, &mut [0]).await?;
                Ok(())
            },
        )?;
        let mut router = Router::new(model(), &pool);
        router.on_connection(stream.into_std()?, started).await?;
        tokio::select! {
            result = ready => result?,
            _ = router.join_next() => panic!("connection finished before the router was dropped"),
        }
        drop(router);

        assert_eq!(client.read(&mut [0]).await?, 0);
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("connection deadline")
}

#[tokio::test]
async fn a_short_connection_finishes_while_another_waits_on_the_same_ring() -> anyhow::Result<()> {
    let deadline = CancellationToken::timeout(Duration::from_secs(5));
    async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut slow = TcpStream::connect(listener.local_addr()?).await?;
        let (slow_stream, _) = listener.accept().await?;
        let mut fast = TcpStream::connect(listener.local_addr()?).await?;
        let (fast_stream, _) = listener.accept().await?;
        let (started, ready) = tokio::sync::oneshot::channel();
        let pool = ConnectionPool::new(
            UringPoolBuilder::new().num_threads(1).max_in_flight_per_worker(2),
            |mut connection, started: Option<tokio::sync::oneshot::Sender<thread::ThreadId>>| async move {
                let worker = thread::current().id();
                if let Some(started) = started {
                    started.send(worker).unwrap();
                }
                let mut byte = [0];
                FuturesReadExt::read_exact(&mut connection, &mut byte).await?;
                assert_eq!(thread::current().id(), worker);
                futures_util::io::AsyncWriteExt::write_all(&mut connection.into_stream()?, &byte).await
            },
        )?;
        let mut router = Router::new(model(), &pool);
        router.on_connection(slow_stream.into_std()?, Some(started)).await?;
        assert_ne!(ready.await?, thread::current().id());
        router.on_connection(fast_stream.into_std()?, None).await?;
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
        Ok(())
    }
    .with_cancel(&deadline)
    .await
    .expect("concurrent connection deadline")
}

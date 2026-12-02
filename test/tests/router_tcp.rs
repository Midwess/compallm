use hero::cancellation::{CancellationToken, FutureExtension};
use router::{Router, connection::ConnectionStorage};
use sec::tasks::uring_task::UringRuntime;
use std::{io, net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tokio_uring::net::{TcpListener, TcpStream as AcceptedStream};

async fn connect(listener: &TcpListener) -> io::Result<(TcpStream, AcceptedStream, SocketAddr)> {
    let client = TcpStream::connect(listener.local_addr()?).await?;
    let (stream, peer) = listener.accept().await?;
    Ok((client, stream, peer))
}

#[test]
fn router_reads_the_header_of_an_accepted_stream() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let (mut client, stream, peer) = connect(&listener).await?;
            let router = Router::new()?;
            let storage = ConnectionStorage::default();

            client
                .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await?;
            router
                .on_connection(storage.open(stream, peer, &[]))
                .await?;
            assert_eq!(client.read(&mut [0]).await?, 0);
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("connection deadline")
    })
}

#[test]
fn a_complete_header_passes_a_partial_header() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let (mut slow, slow_stream, slow_peer) = connect(&listener).await?;
            let (mut fast, fast_stream, fast_peer) = connect(&listener).await?;
            let router = Router::new()?;
            let storage = ConnectionStorage::default();

            slow.write_all(b"GET /slow HTTP/1.1\r\n").await?;
            fast.write_all(b"GET /fast HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await?;
            let slow_route = router.on_connection(storage.open(slow_stream, slow_peer, &[]));
            let fast_route = async {
                router
                    .on_connection(storage.open(fast_stream, fast_peer, &[]))
                    .await?;
                assert_eq!(fast.read(&mut [0]).await?, 0);
                slow.write_all(b"Host: localhost\r\n\r\n").await
            };
            let (slow_result, fast_result) = tokio::join!(slow_route, fast_route);
            slow_result?;
            fast_result?;
            assert_eq!(slow.read(&mut [0]).await?, 0);
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("concurrent connection deadline")
    })
}

#[test]
fn malformed_headers_fail_the_connection() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let (mut client, stream, peer) = connect(&listener).await?;
            let router = Router::new()?;
            let storage = ConnectionStorage::default();

            client.write_all(b"invalid request\r\n\r\n").await?;
            let error = router
                .on_connection(storage.open(stream, peer, &[]))
                .await
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("malformed header deadline")
    })
}

#[test]
fn canceling_dispatch_closes_an_incomplete_connection() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let (mut client, stream, peer) = connect(&listener).await?;
            let router = Router::new()?;
            let storage = ConnectionStorage::default();
            {
                let mut dispatch =
                    std::pin::pin!(router.on_connection(storage.open(stream, peer, &[])));
                assert!(futures_util::poll!(dispatch.as_mut()).is_pending());
            }

            assert_eq!(client.read(&mut [0]).await?, 0);
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("cancellation deadline")
    })
}

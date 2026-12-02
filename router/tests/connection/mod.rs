use super::{Connection, ConnectionStorage, RingBuffers};
use futures_util::{future, io::AsyncReadExt};
use sec::tasks::uring_task::UringRuntime;
use std::{future::Future, io, net, pin::pin, task::Poll, thread};
use tokio_uring::net::TcpStream;

fn socket_pair(storage: &ConnectionStorage, prefix: &[u8]) -> io::Result<(Connection, TcpStream)> {
    let listener = net::TcpListener::bind("127.0.0.1:0")?;
    let client = net::TcpStream::connect(listener.local_addr()?)?;
    let (server, _) = listener.accept()?;
    let connection = storage.open(TcpStream::from_std(server), client.local_addr()?, prefix);
    assert_eq!(connection.peer_addr(), client.local_addr()?);
    Ok((connection, TcpStream::from_std(client)))
}

#[test]
fn large_payloads_can_be_read_flushed_and_answered() -> io::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let storage = ConnectionStorage::new(RingBuffers::register()?);
        let (mut connection, client) = socket_pair(&storage, &[])?;
        let payload: Vec<_> = (0..400 * 1024).map(|index| (index % 251) as u8).collect();
        let expected = payload.clone();
        let worker = thread::current().id();
        let receive = async move {
            let mut received = vec![0; expected.len()];
            connection.read_exact(&mut received).await?;
            assert_eq!(received, expected);
            connection.flush_retention().await?;
            assert_eq!(thread::current().id(), worker);
            connection.write_all(&b"r"[..]).await.0
        };
        let exchange = async move {
            client.write_all(payload).await.0?;
            let (count, reply) = client.read(Vec::with_capacity(1)).await;
            assert_eq!(count?, 1);
            assert_eq!(reply, b"r");
            Ok(())
        };
        let (received, sent) = future::join(receive, exchange).await;
        received?;
        sent
    })
}

#[test]
fn reading_metadata_preserves_the_original_request_bytes() -> io::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let storage = ConnectionStorage::new(RingBuffers::register()?);
        const REQUEST: &[u8] =
            b"POST /v1/chat?stream=true HTTP/1.1\r\nX-Tag: one\r\nX-Tag: \xff\r\nContent-Length: 4\r\n\r\nbody";
        let (prefix, remaining) = REQUEST.split_at(REQUEST.len() - 2);
        let (mut connection, client) = socket_pair(&storage, prefix)?;
        client.write_all(remaining).await.0?;

        assert!(connection.url().is_none());
        assert!(connection.header().is_none());
        assert_eq!(connection.read_url().await?, "/v1/chat?stream=true");
        assert!(connection.header().is_none());
        let header = connection.read_header().await?;
        assert_eq!(header.method(), "POST");
        assert_eq!(header.version(), 1);
        assert_eq!(
            header.fields().collect::<Vec<_>>(),
            [("X-Tag", &b"one"[..]), ("X-Tag", &b"\xff"[..]), ("Content-Length", &b"4"[..])]
        );
        let mut received = [0; REQUEST.len()];
        connection.read_exact(&mut received).await?;
        assert_eq!(received, REQUEST);
        assert_eq!(connection.url(), Some("/v1/chat?stream=true"));
        assert_eq!(connection.header().map(|header| header.fields().len()), Some(3));
        Ok(())
    })
}

#[test]
fn a_pending_read_can_resume_with_a_smaller_buffer() -> io::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let storage = ConnectionStorage::new(RingBuffers::register()?);
        let (mut connection, client) = socket_pair(&storage, &[])?;
        {
            let mut buffer = [0; 16];
            let mut read = pin!(connection.read(&mut buffer));
            std::future::poll_fn(|cx| {
                assert!(read.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
        }
        let (result, buffer) = connection.write_all(&b"early"[..]).await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(buffer, b"early");
        client.write_all(&b"hello"[..]).await.0?;
        for expected in b"hello" {
            let mut byte = [0];
            connection.read_exact(&mut byte).await?;
            assert_eq!(byte, [*expected]);
        }
        connection.into_stream()?.write_all(&b"r"[..]).await.0?;
        let (count, reply) = client.read(Vec::with_capacity(1)).await;
        assert_eq!(count?, 1);
        assert_eq!(reply, b"r");
        Ok(())
    })
}

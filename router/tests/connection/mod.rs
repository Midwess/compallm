use super::{ConnectionStorage, RingBuffers};
use futures_util::{future, io::AsyncReadExt};
use http::{HeaderMap, HeaderValue, Method};
use sec::tasks::uring_task::UringRuntime;
use std::{future::Future, io, net, pin::pin, task::Poll, thread};
use tokio_uring::net::TcpStream;

fn socket_pair() -> io::Result<(TcpStream, net::SocketAddr, TcpStream)> {
    let listener = net::TcpListener::bind("127.0.0.1:0")?;
    let client = net::TcpStream::connect(listener.local_addr()?)?;
    let (server, peer) = listener.accept()?;
    assert_eq!(peer, client.local_addr()?);
    Ok((
        TcpStream::from_std(server),
        peer,
        TcpStream::from_std(client),
    ))
}

#[test]
fn large_payloads_can_be_read_flushed_and_answered() -> io::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let storage = ConnectionStorage::new(RingBuffers::register()?);
        let (socket, peer, client) = socket_pair()?;
        let mut connection =
            storage.open(socket, peer, Method::GET, "/".into(), HeaderMap::new(), &[]);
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
        const URL: &str = "/v1/chat?stream=true";
        let (prefix, remaining) = REQUEST.split_at(REQUEST.len() - 2);
        let (socket, peer, client) = socket_pair()?;
        let mut headers = HeaderMap::new();
        headers.append("x-tag", HeaderValue::from_static("one"));
        headers.append("x-tag", HeaderValue::from_bytes(b"\xff").unwrap());
        headers.insert("content-length", HeaderValue::from_static("4"));
        let mut connection = storage.open(socket, peer, Method::POST, URL.into(), headers.clone(), prefix);

        assert_eq!(connection.peer_addr(), peer);
        assert_eq!(connection.method(), Method::POST);
        assert_eq!(connection.url(), URL);
        assert_eq!(connection.headers(), &headers);
        client.write_all(remaining).await.0?;

        let mut received = [0; REQUEST.len()];
        connection.read_exact(&mut received).await?;
        assert_eq!(received, REQUEST);
        assert_eq!(connection.url(), URL);
        assert_eq!(connection.headers(), &headers);
        Ok(())
    })
}

#[test]
fn a_pending_read_can_resume_with_a_smaller_buffer() -> io::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let storage = ConnectionStorage::new(RingBuffers::register()?);
        let (socket, peer, client) = socket_pair()?;
        let mut connection =
            storage.open(socket, peer, Method::GET, "/".into(), HeaderMap::new(), &[]);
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

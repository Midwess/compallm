use super::ConnectionStorage;
use bytes::Bytes;
use futures_util::future;
use http::{HeaderMap, HeaderValue, Method};
use std::{future::Future, io, net::SocketAddr, pin::pin, task::Poll, thread};
use tokio::{
    io::{AsyncReadExt as TokioReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn socket_pair() -> io::Result<(TcpStream, SocketAddr, TcpStream)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let client = TcpStream::connect(listener.local_addr()?).await?;
    let (server, peer) = listener.accept().await?;
    assert_eq!(peer, client.local_addr()?);
    Ok((server, peer, client))
}

#[tokio::test]
async fn large_payloads_can_be_read_flushed_and_answered() -> io::Result<()> {
    let storage = ConnectionStorage::default();
    let (socket, peer, mut client) = socket_pair().await?;
    let mut connection = storage.open(
        socket,
        peer,
        Method::GET,
        "/".into(),
        HeaderMap::new(),
        Bytes::new(),
    );
    let payload: Vec<_> = (0..400 * 1024).map(|index| (index % 251) as u8).collect();
    let expected = payload.clone();
    let worker = thread::current().id();
    let receive = async move {
        let mut offset = 0;
        while offset < expected.len() {
            let chunk = connection.read_body_chunk(expected.len() - offset).await?;
            assert!(!chunk.is_empty());
            assert_eq!(chunk, &expected[offset..offset + chunk.len()]);
            offset += chunk.len();
        }
        connection.flush_retention().await?;
        offset = 0;
        while offset < expected.len() {
            let chunk = connection
                .read_retained(offset, expected.len() - offset)
                .await?;
            assert!(!chunk.is_empty());
            assert_eq!(chunk, &expected[offset..offset + chunk.len()]);
            offset += chunk.len();
        }
        assert_eq!(thread::current().id(), worker);
        connection.write_all(b"r").await
    };
    let exchange = async move {
        client.write_all(&payload).await?;
        assert_eq!(client.read_u8().await?, b'r');
        Ok(())
    };
    let (received, sent) = future::join(receive, exchange).await;
    received?;
    sent
}

#[tokio::test]
async fn reading_metadata_preserves_the_original_request_bytes() -> io::Result<()> {
    let storage = ConnectionStorage::default();
    const REQUEST: &[u8] =
        b"POST /v1/chat?stream=true HTTP/1.1\r\nX-Tag: one\r\nX-Tag: \xff\r\nContent-Length: 4\r\n\r\nbody";
    const URL: &str = "/v1/chat?stream=true";
    let (prefix, remaining) = REQUEST.split_at(REQUEST.len() - 2);
    let (socket, peer, mut client) = socket_pair().await?;
    let mut headers = HeaderMap::new();
    headers.append("x-tag", HeaderValue::from_static("one"));
    headers.append("x-tag", HeaderValue::from_bytes(b"\xff").unwrap());
    headers.insert("content-length", HeaderValue::from_static("4"));
    let mut connection = storage.open(
        socket,
        peer,
        Method::POST,
        URL.into(),
        headers.clone(),
        Bytes::from_static(prefix),
    );

    assert_eq!(connection.peer_addr(), peer);
    assert_eq!(connection.method(), Method::POST);
    assert_eq!(connection.url(), URL);
    assert_eq!(connection.headers(), &headers);
    client.write_all(remaining).await?;

    let first = connection.read_body_chunk(REQUEST.len()).await?;
    assert_eq!(first, prefix);
    assert_eq!(first.as_ptr(), prefix.as_ptr());
    assert_eq!(
        connection.read_body_chunk(remaining.len()).await?,
        remaining
    );
    connection.flush_retention().await?;
    assert_eq!(connection.read_retained(0, REQUEST.len()).await?, prefix);
    assert_eq!(
        connection
            .read_retained(prefix.len(), remaining.len())
            .await?,
        remaining
    );
    assert_eq!(connection.url(), URL);
    assert_eq!(connection.headers(), &headers);
    Ok(())
}

#[tokio::test]
async fn a_pending_read_can_resume_with_a_smaller_buffer() -> io::Result<()> {
    let storage = ConnectionStorage::default();
    let (socket, peer, mut client) = socket_pair().await?;
    let mut connection = storage.open(
        socket,
        peer,
        Method::GET,
        "/".into(),
        HeaderMap::new(),
        Bytes::new(),
    );
    {
        let mut read = pin!(connection.read_body_chunk(16));
        std::future::poll_fn(|cx| {
            assert!(read.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }
    connection.write_all(b"e").await?;
    assert_eq!(client.read_u8().await?, b'e');
    client.write_all(b"hello").await?;
    for expected in b"hello" {
        assert_eq!(connection.read_body_chunk(1).await?, &[*expected]);
    }
    connection.into_stream()?.write_all(b"r").await?;
    assert_eq!(client.read_u8().await?, b'r');
    Ok(())
}

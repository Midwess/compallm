use axum::http::{HeaderMap, Method};
use hero::cancellation::{CancellationToken, FutureExtension};
use router::{Router, connection::ConnectionStorage};
use sec::tasks::uring_task::UringRuntime;
use std::{io, net::SocketAddr, time::Duration};
use tokio::{io::AsyncReadExt, net::TcpStream};
use tokio_uring::net::{TcpListener, TcpStream as AcceptedStream};

async fn connect(listener: &TcpListener) -> io::Result<(TcpStream, AcceptedStream, SocketAddr)> {
    let client = TcpStream::connect(listener.local_addr()?).await?;
    let (stream, peer) = listener.accept().await?;
    Ok((client, stream, peer))
}

#[test]
fn router_responds_with_the_supplied_request_metadata() -> anyhow::Result<()> {
    UringRuntime::new(&tokio_uring::builder())?.block_on(async {
        let deadline = CancellationToken::timeout(Duration::from_secs(5));
        async {
            let listener = TcpListener::bind("127.0.0.1:0".parse()?)?;
            let (mut client, stream, peer) = connect(&listener).await?;
            let router = Router::new()?;
            let storage = ConnectionStorage::default();

            let connection = storage.open(
                stream,
                peer,
                Method::POST,
                "/v1/responses".into(),
                HeaderMap::new(),
                &[],
            );
            router.on_connection(connection).await?;
            let mut response = Vec::new();
            client.read_to_end(&mut response).await?;
            assert!(response.starts_with(b"HTTP/1.1 501 "));
            Ok(())
        }
        .with_cancel(&deadline)
        .await
        .expect("connection deadline")
    })
}

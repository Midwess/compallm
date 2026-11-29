use std::io;
use tokio::net::TcpListener;

pub async fn bind_tcp_listener(start: u16) -> io::Result<TcpListener> {
    if !(1..=50100).contains(&start) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "API starting port must be between 1 and 50100",
        ));
    }
    hero::tcp::listener::find_tcp_listener(Some(start))
        .await
        .map(|connection| connection.listener)
        .map_err(io::Error::other)
}

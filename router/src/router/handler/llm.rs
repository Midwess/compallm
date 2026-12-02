use crate::{Connection, router::is_llm_target};
use sec::Mut;
use std::io;

pub(in crate::router) async fn respond(mut connection: Mut<'_, Connection>) -> io::Result<()> {
    if !is_llm_target(connection.url()) {
        return Ok(());
    }
    let response: &[u8] = if connection.method() == http::Method::POST {
        b"HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    } else {
        b"HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    };
    connection.write_all(response).await.0
}

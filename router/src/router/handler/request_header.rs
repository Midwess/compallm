use super::super::events::ConnectionEvent;
use crate::connection::Connection;
use sec::Mut;
use std::io;

/// Reads the HTTP/1 request head and emits [ConnectionEvent::HeaderReady] on success.
pub async fn read(mut connection: Mut<'_, Connection>) -> io::Result<Option<ConnectionEvent>> {
    connection.read_header().await?;
    Ok(Some(ConnectionEvent::HeaderReady))
}

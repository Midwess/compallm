use super::{Router, handler::authorization::GatewayAuthentication, protocol::RequestProtocol};
use crate::connection::Connection;
use http::Method;
use sec::Components;
use std::io;

impl Router {
    pub(super) async fn reject_request(components: &Components) -> io::Result<bool> {
        let response: &[u8] = if components.read::<Option<RequestProtocol>>()?.is_none() {
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        } else if components.read::<Connection>()?.method() != Method::POST {
            b"HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        } else {
            match &*components.read::<GatewayAuthentication>()? {
                Ok(Some(_)) => return Ok(false),
                Ok(None) => b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                Err(_) => b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            }
        };

        components
            .write::<Connection>()?
            .write_all(response)
            .await
            .0?;
        Ok(true)
    }
}

use super::handler::response_preset::ResponsePreset;
use super::{Router, handler::authorization::GatewayAuthentication, protocol::RequestProtocol};
use crate::connection::Connection;
use http::Method;
use sec::Components;
use std::io;

impl Router {
    pub(super) async fn reject_request(components: &Components) -> io::Result<bool> {
        let response = if components.read::<Option<RequestProtocol>>()?.is_none() {
            ResponsePreset::NotFound
        } else if components.read::<Connection>()?.method() != Method::POST {
            ResponsePreset::MethodNotAllowed
        } else {
            match &*components.read::<GatewayAuthentication>()? {
                Ok(Some(_)) => return Ok(false),
                Ok(None) => ResponsePreset::Unauthorized,
                Err(_) => ResponsePreset::ServiceUnavailable,
            }
        };

        components
            .write::<Connection>()?
            .write_all(response.as_bytes())
            .await
            .0?;
        Ok(true)
    }
}

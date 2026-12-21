use super::handler::decode_request::RequestRejection;
use super::handler::response_string::ResponseString;
use super::{
    Router, RouterError, handler::authorization::GatewayAuthentication, protocol::RequestProtocol,
};
use crate::connection::Connection;
use http::Method;
use sec::Components;

impl Router {
    pub(super) async fn write_request_rejection(
        components: &Components,
        rejection: RequestRejection,
    ) -> Result<(), RouterError> {
        let mut connection = components.write::<Connection>()?;
        let message = match rejection {
            RequestRejection::Response(response) => {
                connection
                    .write_all(response.as_bytes())
                    .await
                    .map_err(RouterError::RejectionWrite)?;
                return connection
                    .finish_rejection()
                    .await
                    .map_err(RouterError::RejectionWrite);
            }
            RequestRejection::BadRequest(message) => message,
        };
        let error = serde_json::json!({"type": "invalid_request_error", "message": message});
        let anthropic = matches!(
            *components.read::<Option<RequestProtocol>>()?,
            Some(RequestProtocol::Messages)
        );
        let body = if anthropic {
            serde_json::json!({"type": "error", "error": error})
        } else {
            serde_json::json!({"error": error})
        };
        let body = serde_json::to_vec(&body).map_err(RouterError::RejectionEncode)?;
        let headers = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        connection
            .write_all(headers.as_bytes())
            .await
            .map_err(RouterError::RejectionWrite)?;
        connection
            .write_all(&body)
            .await
            .map_err(RouterError::RejectionWrite)?;
        connection
            .finish_rejection()
            .await
            .map_err(RouterError::RejectionWrite)
    }

    pub(super) async fn reject_request(components: &Components) -> Result<bool, RouterError> {
        let response = if components.read::<Option<RequestProtocol>>()?.is_none() {
            ResponseString::NotFound
        } else if components.read::<Connection>()?.method() != Method::POST {
            ResponseString::MethodNotAllowed
        } else {
            match &*components.read::<GatewayAuthentication>()? {
                Ok(Some(_)) => return Ok(false),
                Ok(None) => ResponseString::Unauthorized,
                Err(error) => error.response(),
            }
        };

        Self::write_request_rejection(components, RequestRejection::Response(response)).await?;
        Ok(true)
    }
}

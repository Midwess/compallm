use super::{
    decode_request::RequestDecode,
    encode_response::transcode,
    forward_request::UpstreamResponse,
    protocol::RequestProtocol,
    response_string::ResponseString,
    select_response_codec::{ResponseDecoder, ResponseEncoder},
};
use crate::{Connection, IO_BUFFER_BYTES, connection::ChunkBuffer, router::RouterError};
use hero::cancellation::FutureExtension;
use reqwless::{request::Method, response::Response};
use sea_orm::DatabaseConnection;
use sec::{Mut, Read, Res};

pub(in crate::router) struct ResponseBuffers {
    headers: Box<[u8]>,
    input: Box<[u8]>,
}

impl Default for ResponseBuffers {
    fn default() -> Self {
        Self {
            headers: vec![0; IO_BUFFER_BYTES].into_boxed_slice(),
            input: vec![0; IO_BUFFER_BYTES].into_boxed_slice(),
        }
    }
}

pub(super) struct ClientResponse<'a> {
    connection: &'a mut Connection,
    headers: ResponseString,
    started: bool,
}

impl ClientResponse<'_> {
    pub(super) async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), RouterError> {
        if !self.started {
            self.started = true;
            self.connection
                .write_all(self.headers.as_bytes())
                .await
                .map_err(RouterError::ClientWrite)?;
        }
        self.connection
            .write_all(chunk)
            .await
            .map_err(RouterError::ClientWrite)
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::router) async fn forward_response(
    database: Res<'_, DatabaseConnection>,
    mut connection: Mut<'_, Connection>,
    mut upstream: Mut<'_, Option<UpstreamResponse>>,
    mut decoder: Mut<'_, Option<ResponseDecoder>>,
    mut encoder: Mut<'_, Option<ResponseEncoder>>,
    request: Read<'_, RequestDecode>,
    protocol: Read<'_, Option<RequestProtocol>>,
    mut buffers: Mut<'_, ResponseBuffers>,
    mut output: Mut<'_, ChunkBuffer>,
) -> Result<(), RouterError> {
    let Some(UpstreamResponse {
        mut socket,
        deadline,
        health,
        ..
    }) = upstream.take()
    else {
        return Err(RouterError::State("upstream response missing"));
    };
    let mut probe_pending = health.is_probe();
    let decoder = decoder
        .take()
        .ok_or(RouterError::State("response decoder missing"))?;
    let encoder = encoder
        .take()
        .ok_or(RouterError::State("response encoder missing"))?;
    let RequestDecode::Decoded { stream, .. } = *request else {
        return Err(RouterError::State("response request mode missing"));
    };
    let protocol = protocol
        .as_ref()
        .ok_or(RouterError::State("response protocol missing"))?;
    let headers = match (protocol, stream) {
        (_, false) => ResponseString::Json,
        (RequestProtocol::OllamaChat, true) => ResponseString::Ndjson,
        (_, true) => ResponseString::Sse,
    };
    let mut client = ClientResponse {
        connection: &mut connection,
        headers,
        started: false,
    };
    let ResponseBuffers { headers, input } = &mut *buffers;
    let result = async {
        let response = Response::read(&mut socket, Method::POST, headers)
            .await
            .map_err(RouterError::UpstreamResponseHeaders)?;
        if probe_pending && (200..300).contains(&response.status.0) {
            probe_pending = false;
            if health.record_success(&database).await.is_err() {
                tracing::warn!("Could not clear upstream probe lease");
            }
        }
        validate_headers(&response)?;
        transcode(
            &mut response.body().reader(),
            input,
            decoder,
            encoder,
            &mut output,
            &mut client,
        )
        .await
    }
    .with_cancel(&deadline)
    .await
    .unwrap_or(Err(RouterError::UpstreamTimeout));
    if probe_pending
        && let Err(error) = &result
        && !error.is_retryable_request()
        && health.record_failure(&database).await.is_err()
    {
        tracing::warn!("Could not record upstream probe failure");
    }
    let write_result = match (result, client.started) {
        (Ok(()), true) => client.connection.write_all(b"0\r\n\r\n").await,
        (Ok(()), false) => {
            client
                .connection
                .write_all(ResponseString::BadGateway.as_bytes())
                .await
        }
        (Err(error), false) if error.is_retryable_request() => return Err(error),
        (Err(error), false) => {
            client
                .connection
                .write_all(error.response().as_bytes())
                .await
        }
        (Err(error), true) => return Err(error),
    };
    write_result.map_err(RouterError::ClientWrite)
}

fn validate_headers<C: embedded_io_async::Read>(
    response: &Response<'_, '_, C>,
) -> Result<(), RouterError> {
    if !(200..300).contains(&response.status.0) {
        return Err(RouterError::UpstreamStatus(response.status.0));
    }
    let mut length_seen = false;
    let mut chunked = false;
    for (name, value) in response.headers() {
        if name.eq_ignore_ascii_case("content-length") {
            if length_seen {
                return Err(RouterError::InvalidUpstreamResponse(
                    "invalid HTTP body headers",
                ));
            }
            length_seen = true;
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case(b"chunked") {
                return Err(RouterError::InvalidUpstreamResponse(
                    "invalid HTTP body headers",
                ));
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-encoding")
            && !value.eq_ignore_ascii_case(b"identity")
        {
            return Err(RouterError::InvalidUpstreamResponse(
                "invalid HTTP body headers",
            ));
        }
    }
    if length_seen && chunked {
        return Err(RouterError::InvalidUpstreamResponse(
            "invalid HTTP body headers",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/upstream/mod.rs"]
mod tests;

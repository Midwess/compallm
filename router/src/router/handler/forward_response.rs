use super::{
    decode_request::RequestDecode,
    encode_response::transcode,
    forward_request::UpstreamResponse,
    protocol::RequestProtocol,
    response_string::ResponseString,
    select_response_codec::{ResponseDecoder, ResponseEncoder},
};
use crate::{Connection, IO_BUFFER_BYTES, connection::ChunkBuffer};
use hero::cancellation::FutureExtension;
use reqwless::{request::Method, response::Response};
use sec::{Mut, Read};
use std::io;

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
    pub(super) async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), ResponseString> {
        if !self.started {
            self.started = true;
            self.connection
                .write_all(self.headers.as_bytes())
                .await
                .map_err(|_| ResponseString::BadGateway)?;
        }
        self.connection
            .write_all(chunk)
            .await
            .map_err(|_| ResponseString::BadGateway)
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::router) async fn forward_response(
    mut connection: Mut<'_, Connection>,
    mut upstream: Mut<'_, Option<UpstreamResponse>>,
    mut decoder: Mut<'_, Option<ResponseDecoder>>,
    mut encoder: Mut<'_, Option<ResponseEncoder>>,
    request: Read<'_, RequestDecode>,
    protocol: Read<'_, Option<RequestProtocol>>,
    mut buffers: Mut<'_, ResponseBuffers>,
    mut output: Mut<'_, ChunkBuffer>,
) -> io::Result<()> {
    let Some(UpstreamResponse {
        mut socket,
        deadline,
        ..
    }) = upstream.take()
    else {
        return Err(io::Error::other("upstream response missing"));
    };
    let decoder = decoder
        .take()
        .ok_or_else(|| io::Error::other("response decoder missing"))?;
    let encoder = encoder
        .take()
        .ok_or_else(|| io::Error::other("response encoder missing"))?;
    let RequestDecode::Decoded { stream, .. } = *request else {
        return Err(io::Error::other("response request mode missing"));
    };
    let protocol = protocol
        .as_ref()
        .ok_or_else(|| io::Error::other("response protocol missing"))?;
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
            .map_err(|_| ResponseString::BadGateway)?;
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
    .unwrap_or(Err(ResponseString::GatewayTimeout));
    match (result, client.started) {
        (Ok(()), true) => client.connection.write_all(b"0\r\n\r\n").await,
        (Ok(()), false) => {
            client
                .connection
                .write_all(ResponseString::BadGateway.as_bytes())
                .await
        }
        (Err(response), false) => client.connection.write_all(response.as_bytes()).await,
        (Err(_), true) => Ok(()),
    }
}

fn validate_headers<C: embedded_io_async::Read>(
    response: &Response<'_, '_, C>,
) -> Result<(), ResponseString> {
    let bad_gateway = ResponseString::BadGateway;
    if !(200..300).contains(&response.status.0) {
        return Err(bad_gateway);
    }
    let mut length_seen = false;
    let mut chunked = false;
    for (name, value) in response.headers() {
        if name.eq_ignore_ascii_case("content-length") {
            if length_seen {
                return Err(bad_gateway);
            }
            length_seen = true;
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case(b"chunked") {
                return Err(bad_gateway);
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-encoding")
            && !value.eq_ignore_ascii_case(b"identity")
        {
            return Err(bad_gateway);
        }
    }
    if length_seen && chunked {
        return Err(bad_gateway);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/upstream/mod.rs"]
mod tests;

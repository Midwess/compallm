use super::{
    encode_response::transcode, forward_request::UpstreamResponse, handle_usage::ReceivedUsage,
    response_string::ResponseString, select_provider::SelectedProvider,
    select_response_codec::ResponseCodecs,
};
use crate::{
    Connection, IO_BUFFER_BYTES,
    connection::ChunkBuffer,
    router::{ConnectionEvent, RouterError},
};
use hero::cancellation::{CancellationToken, FutureExtension};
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

#[sec::stream_events]
pub(in crate::router) async fn forward_response(
    mut connection: Mut<'_, Connection>,
    mut upstream: Mut<'_, Option<UpstreamResponse>>,
    mut codecs: Mut<'_, Option<ResponseCodecs>>,
    mut buffers: Mut<'_, ResponseBuffers>,
    mut output: Mut<'_, ChunkBuffer>,
    mut selected: Mut<'_, Result<SelectedProvider, RouterError>>,
    database: Res<'_, DatabaseConnection>,
    usage: Read<'_, ReceivedUsage>,
) -> Result<(), RouterError> {
    usage.delivered.set(false);
    let Some(UpstreamResponse {
        mut socket,
        deadline,
        ..
    }) = upstream.take()
    else {
        return Err(RouterError::State("upstream response missing"));
    };
    let ResponseCodecs {
        decoder,
        encoder,
        headers,
    } = codecs
        .take()
        .ok_or(RouterError::State("response codecs missing"))?;
    let mut client = ClientResponse {
        connection: &mut connection,
        headers,
        started: false,
    };
    let ResponseBuffers { headers, input } = &mut *buffers;
    let selected = selected
        .as_mut()
        .map_err(|_| RouterError::State("provider not selected"))?;
    let result = async {
        let probe_deadline = selected
            .probe
            .as_ref()
            .map(|probe| deadline.child_timeout(probe.remaining()));
        let response = Response::read(&mut socket, Method::POST, headers)
            .with_cancel(probe_deadline.as_ref().unwrap_or(&deadline))
            .await
            .map_err(|_| RouterError::UpstreamTimeout)
            .and_then(|response| response.map_err(RouterError::UpstreamResponseHeaders));
        if !CancellationToken::is_current_cancelled()
            && let Some(probe) = selected.probe.take()
        {
            let healthy = response
                .as_ref()
                .is_ok_and(|response| (200..300).contains(&response.status.0));
            probe.finish(&database, healthy).await?;
        }
        let response = response?;
        validate_headers(&response)?;
        transcode(
            &mut response.body().reader(),
            input,
            decoder,
            encoder,
            &mut output,
            &mut client,
            async |report| {
                usage.report.set(Some(report));
                yield_event!(ConnectionEvent::UsageReceived);
            },
        )
        .with_cancel(&deadline)
        .await
        .unwrap_or(Err(RouterError::UpstreamTimeout))
    }
    .await;
    let write_result = match (result, client.started) {
        (Ok(()), true) => {
            let result = client.connection.write_all(b"0\r\n\r\n").await;
            usage.delivered.set(result.is_ok());
            result
        }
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

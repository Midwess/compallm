use super::{
    decode_response::read_body_chunk,
    encode_response::transcode,
    forward_request::UpstreamResponse,
    handle_usage::ReceivedUsage,
    response_string::ResponseString,
    select_provider::SelectedProvider,
    select_response_codec::{ResponseBody, ResponseCodecs},
};
use crate::{
    Connection, IO_BUFFER_BYTES,
    connection::{ChunkBuffer, ChunkTarget, ChunkWriter},
    router::{ConnectionEvent, RouterError},
};
use codec::{
    decoder::DecoderError,
    llm::text::{
        component::ResponseUsage,
        response::native::{NativeEvent, NativePhase, NativeResponse},
    },
};
use hero::cancellation::{CancellationToken, FutureExtension};
use reqwless::{
    request::Method,
    response::{BodyReader, Response},
};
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

impl ChunkTarget for ClientResponse<'_> {
    type Error = RouterError;

    async fn write_frame(&mut self, frame: &[u8]) -> Result<(), RouterError> {
        self.write_chunk(frame).await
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
    let Some(UpstreamResponse {
        mut socket,
        deadline,
        ..
    }) = upstream.take()
    else {
        return Err(RouterError::State("upstream response missing"));
    };
    let ResponseCodecs {
        body: plan,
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
        let status = response.status.0;
        let headers = validate_headers(&response);
        let mut body = response.body().reader();
        let report_usage = async |report| {
            usage.report.set(Some(report));
            yield_event!(ConnectionEvent::UsageReceived);
        };
        async {
            match plan {
                ResponseBody::Native(_) if is_request_rejection(status) => {
                    forward_rejection(&mut body, status, input, client.connection).await?;
                    usage
                        .error
                        .set(Some(RouterError::UpstreamStatus(status).to_string()));
                    Ok(Delivery::Complete)
                }
                ResponseBody::Native(forwarding) => {
                    headers?;
                    let outcome = forward_native_body(
                        &mut body,
                        input,
                        *forwarding,
                        &mut output,
                        &mut client,
                        report_usage,
                    )
                    .await?;
                    if matches!(outcome, NativeOutcome::ProviderError) {
                        usage
                            .error
                            .set(Some("upstream provider reported an error".into()));
                    }
                    Ok(Delivery::Chunked)
                }
                ResponseBody::Translated { decoder, encoder } => {
                    headers?;
                    transcode(
                        &mut body,
                        input,
                        *decoder,
                        encoder,
                        &mut output,
                        &mut client,
                        report_usage,
                    )
                    .await?;
                    Ok(Delivery::Chunked)
                }
            }
        }
        .with_cancel(&deadline)
        .await
        .unwrap_or(Err(RouterError::UpstreamTimeout))
    }
    .await;
    let write_result = match (result, client.started) {
        (Ok(Delivery::Complete), _) => Ok(()),
        (Ok(Delivery::Chunked), true) => client
            .connection
            .write_all(b"0\r\n\r\n")
            .with_cancel(&deadline)
            .await
            .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into())),
        (Ok(Delivery::Chunked), false) => {
            usage
                .error
                .set(Some("upstream provider returned an empty response".into()));
            client
                .connection
                .write_all(ResponseString::BadGateway.as_bytes())
                .await
        }
        (Err(error), false) if error.is_retryable_request() => return Err(error),
        (Err(error), false) => {
            usage.error.set(Some(error.to_string()));
            client
                .connection
                .write_all(error.response().as_bytes())
                .await
        }
        (Err(error), true) => return Err(error),
    };
    write_result.map_err(RouterError::ClientWrite)
}

/// What the router still owes the client after the body.
enum Delivery {
    Chunked,
    Complete,
}

/// Statuses with which a provider rejects the content of a request.
fn is_request_rejection(status: u16) -> bool {
    matches!(status, 400 | 413 | 422)
}

/// Returns the provider's explanation, since the router did not check the request itself.
async fn forward_rejection<B: embedded_io_async::Read>(
    body: &mut BodyReader<B>,
    status: u16,
    input: &mut [u8],
    connection: &mut Connection,
) -> Result<(), RouterError> {
    const MAX_BYTES: usize = 1024 * 1024;
    let mut error = Vec::new();
    loop {
        let count = read_body_chunk(body, input).await?;
        if count == 0 {
            break;
        }
        if error.len() + count > MAX_BYTES {
            return Err(RouterError::UpstreamStatus(status));
        }
        error.extend_from_slice(&input[..count]);
    }
    if serde_json::from_slice::<serde_json::Value>(&error).is_err() {
        return Err(RouterError::UpstreamStatus(status));
    }
    let headers = format!(
        "HTTP/1.1 {status} Request Rejected\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        error.len()
    );
    connection
        .write_all(headers.as_bytes())
        .await
        .map_err(RouterError::ClientWrite)?;
    connection
        .write_all(&error)
        .await
        .map_err(RouterError::ClientWrite)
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

/// Response whose body already matches the client protocol.
pub(in crate::router) struct NativeForwarding {
    response: NativeResponse,
    framing: NativeFraming,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NativeFraming {
    Json,
    Sse,
    /// Chat stream whose usage the client did not request.
    SseWithoutUsage,
}

/// How the provider ended a response that reached the client.
enum NativeOutcome {
    Complete,
    ProviderError,
}

impl NativeForwarding {
    pub(super) fn new(response: NativeResponse, framing: NativeFraming) -> Self {
        Self { response, framing }
    }
}

/// Sends the provider response to the client and reports its usage.
///
/// Unchanged bytes are read straight into the output buffer. Only a stream that loses its usage
/// goes through `input`.
async fn forward_native_body<B: embedded_io_async::Read>(
    upstream: &mut BodyReader<B>,
    input: &mut [u8],
    forwarding: NativeForwarding,
    buffer: &mut ChunkBuffer,
    target: &mut ClientResponse<'_>,
    mut on_usage: impl AsyncFnMut(ResponseUsage),
) -> Result<NativeOutcome, RouterError> {
    let NativeForwarding {
        mut response,
        framing,
    } = forwarding;
    let mut outcome = NativeOutcome::Complete;
    match framing {
        NativeFraming::Json => {
            return forward_document(upstream, response, buffer, target, on_usage).await;
        }
        NativeFraming::Sse => loop {
            let count = read_body_chunk(upstream, buffer.payload()).await?;
            if count == 0 {
                break;
            }
            let mut events = &buffer.payload()[..count];
            while let Some(event) = response.next_event(&mut events).map_err(decode_error)? {
                outcome.observe(event.phase, target.started)?;
                if let Some(usage) = event.usage {
                    on_usage(usage).await;
                }
            }
            target.write_chunk(buffer.frame(count)).await?;
        },
        NativeFraming::SseWithoutUsage => {
            let mut writer = ChunkWriter::new(buffer);
            loop {
                let count = read_body_chunk(upstream, input).await?;
                if count == 0 {
                    break;
                }
                let mut events = &input[..count];
                while let Some(event) = response.next_event(&mut events).map_err(decode_error)? {
                    outcome.observe(event.phase, target.started)?;
                    if let Some(usage) = event.usage {
                        on_usage(usage).await;
                    }
                    if let Some([before, after]) = event.without_usage {
                        for part in [b"data: ", before, after, b"\n\n"] {
                            writer.write(part, target).await?;
                        }
                    }
                }
                writer.flush(target).await?;
            }
        }
    }
    if response.finished() {
        Ok(outcome)
    } else {
        Err(RouterError::InvalidUpstreamResponse(
            "incomplete encoded response",
        ))
    }
}

/// Holds a JSON response until it is complete, so an error can still become a status code.
async fn forward_document<B: embedded_io_async::Read>(
    upstream: &mut BodyReader<B>,
    mut response: NativeResponse,
    buffer: &mut ChunkBuffer,
    target: &mut ClientResponse<'_>,
    mut on_usage: impl AsyncFnMut(ResponseUsage),
) -> Result<NativeOutcome, RouterError> {
    // Stays empty while the response fits the output buffer.
    let mut large = Vec::new();
    let mut length = 0;
    loop {
        if length == IO_BUFFER_BYTES {
            large.extend_from_slice(buffer.payload());
            length = 0;
        }
        let count = read_body_chunk(upstream, &mut buffer.payload()[length..]).await?;
        if count == 0 {
            break;
        }
        length += count;
    }
    if !large.is_empty() {
        large.extend_from_slice(&buffer.payload()[..length]);
    }
    let body = if large.is_empty() {
        &buffer.payload()[..length]
    } else {
        &large
    };
    let NativeEvent { usage, phase, .. } = response.read_document(body).map_err(decode_error)?;
    let mut outcome = NativeOutcome::Complete;
    outcome.observe(phase, target.started)?;
    if let Some(usage) = usage {
        on_usage(usage).await;
    }
    if large.is_empty() {
        target.write_chunk(buffer.frame(length)).await?;
    } else {
        let mut writer = ChunkWriter::new(buffer);
        writer.write(&large, target).await?;
        writer.flush(target).await?;
    }
    Ok(outcome)
}

impl NativeOutcome {
    /// An error before the first byte fails the attempt. A later one only marks the outcome.
    fn observe(&mut self, phase: NativePhase, started: bool) -> Result<(), RouterError> {
        match phase {
            NativePhase::Error if !started => return Err(provider_error()),
            NativePhase::Error | NativePhase::Failed => *self = Self::ProviderError,
            NativePhase::Open | NativePhase::Finished => {}
        }
        Ok(())
    }
}

fn decode_error(error: DecoderError) -> RouterError {
    RouterError::ResponseDecode(Box::new(error))
}

fn provider_error() -> RouterError {
    RouterError::InvalidUpstreamResponse("provider returned an error event")
}

#[cfg(test)]
#[path = "../../../tests/upstream/mod.rs"]
mod tests;

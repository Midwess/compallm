use super::protocol::{RequestDecoder, RequestProtocol};
use super::response_string::ResponseString;
use crate::{Connection, IO_BUFFER_BYTES, connection::RetentionWriteError};
use codec::{
    decoder::{Decoder, DecoderError, DecoderStatus},
    llm::text::{
        component::TextRequestComponent,
        protocol::anthropic::request::{AnthropicSystemDecoder, AnthropicSystemLocation},
    },
};
use http::{
    HeaderMap,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, EXPECT, TRANSFER_ENCODING},
};
use sec::{Mut, Read};
use std::io;

const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub(in crate::router) enum RequestDecode {
    #[default]
    Pending,
    Decoded {
        model: Option<String>,
        body: RetainedRequest,
        stream: bool,
        include_usage: bool,
    },
    Rejected(RequestRejection),
}

#[derive(Clone, Copy)]
pub(in crate::router) struct RetainedRequest {
    length: usize,
    system: Option<AnthropicSystemLocation>,
}

impl RetainedRequest {
    pub(super) fn has_system(self) -> bool {
        self.system.is_some()
    }
}

#[derive(Clone, Copy)]
pub(in crate::router) enum RequestRejection {
    Response(ResponseString),
    BadRequest(&'static str),
}

pub(in crate::router) async fn decode_request(
    mut connection: Mut<'_, Connection>,
    protocol: Read<'_, Option<RequestProtocol>>,
    mut result: Mut<'_, RequestDecode>,
) -> io::Result<()> {
    let protocol = protocol
        .as_ref()
        .ok_or_else(|| io::Error::other("request protocol missing"))?;
    let length = match body_length(connection.headers()) {
        Ok(length) => length,
        Err(response) => {
            *result = RequestDecode::Rejected(response);
            return Ok(());
        }
    };
    if connection.headers().contains_key(EXPECT) {
        connection
            .write_all(ResponseString::Continue.as_bytes())
            .await?;
    }

    let mut model = None;
    let mut stream = protocol.stream_action();
    let mut include_usage = false;
    match decode_components(
        &mut connection,
        BodySource::Live(length),
        protocol.request_decoder(),
        async |component| {
            match component {
                TextRequestComponent::Model(value) => model = Some(value.to_owned()),
                TextRequestComponent::Stream(value) => stream = value,
                TextRequestComponent::StreamOptions(options) => {
                    include_usage = options.and_then(|options| options.include_usage) == Some(true);
                }
                _ => {}
            }
            Ok(())
        },
    )
    .await
    {
        Ok(body) => {
            *result = RequestDecode::Decoded {
                model,
                body,
                stream,
                include_usage,
            }
        }
        Err(error)
            if error
                .get_ref()
                .is_some_and(|source| source.is::<RetentionWriteError>()) =>
        {
            *result = RequestDecode::Rejected(RequestRejection::Response(
                ResponseString::ServiceUnavailable,
            ));
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            let message = match error
                .get_ref()
                .and_then(|source| source.downcast_ref::<DecoderError>())
            {
                Some(
                    DecoderError::InvalidInput(message)
                    | DecoderError::Unsupported(message)
                    | DecoderError::LimitExceeded(message),
                ) => message,
                Some(DecoderError::IncompleteInput) => "The request body is incomplete.",
                _ => "The request body could not be decoded.",
            };
            *result = RequestDecode::Rejected(RequestRejection::BadRequest(message));
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

fn body_length(headers: &HeaderMap) -> Result<usize, RequestRejection> {
    if headers.contains_key(TRANSFER_ENCODING) {
        return Err(RequestRejection::BadRequest(
            "Transfer-Encoding is not supported. Send a Content-Length header.",
        ));
    }
    for (name, value, response) in [
        (
            CONTENT_ENCODING,
            "identity",
            ResponseString::UnsupportedMediaType,
        ),
        (EXPECT, "100-continue", ResponseString::ExpectationFailed),
    ] {
        let mut values = headers.get_all(name).iter();
        if let Some(header) = values.next()
            && (values.next().is_some()
                || !header.as_bytes().eq_ignore_ascii_case(value.as_bytes()))
        {
            return Err(RequestRejection::Response(response));
        }
    }
    let mut lengths = headers.get_all(CONTENT_LENGTH).iter();
    let invalid_length =
        RequestRejection::BadRequest("Send exactly one valid Content-Length header.");
    let length = lengths.next().ok_or(invalid_length)?.as_bytes();
    if lengths.next().is_some() || length.is_empty() || !length.iter().all(u8::is_ascii_digit) {
        return Err(invalid_length);
    }
    let length = std::str::from_utf8(length).map_err(|_| invalid_length)?;
    length
        .parse::<usize>()
        .ok()
        .filter(|&length| length <= MAX_BODY_BYTES)
        .ok_or(RequestRejection::Response(ResponseString::PayloadTooLarge))
}

#[derive(Clone, Copy)]
pub(super) enum BodySource {
    Live(usize),
    Retained(RetainedRequest),
}

pub(super) async fn decode_components(
    connection: &mut Connection,
    source: BodySource,
    decoder: RequestDecoder<'_>,
    mut consume: impl AsyncFnMut(TextRequestComponent<&str>) -> io::Result<()>,
) -> io::Result<RetainedRequest> {
    let mut offset = 0;
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let (length, mut pending_system) = match source {
        BodySource::Live(length) => (length, None),
        BodySource::Retained(body) => (body.length, body.system),
    };
    let mut decoder = match (source, decoder) {
        (BodySource::Live(_), RequestDecoder::Messages(decoder)) => {
            RequestDecoder::Messages(decoder.with_system_index())
        }
        (BodySource::Retained(body), RequestDecoder::Messages(decoder)) if body.has_system() => {
            RequestDecoder::Messages(decoder.with_replayed_system())
        }
        (_, decoder) => decoder,
    };
    loop {
        // Only seek once the decoder has released the previous input slice.
        if let Some(system) = pending_system
            && system.messages_start() == offset
        {
            decode_system(connection, system, &mut consume).await?;
            pending_system = None;
        }
        let end = pending_system.map_or(length, AnthropicSystemLocation::messages_start);
        let remaining = end - offset;
        let mut input = if remaining == 0 {
            &[][..]
        } else {
            let input = match source {
                BodySource::Live(_) => {
                    connection
                        .read_body_chunk(remaining.min(IO_BUFFER_BYTES))
                        .await?
                }
                BodySource::Retained(_) => connection
                    .read_retained(offset, remaining)
                    .await
                    .map_err(|error| io::Error::other(RetentionReadError(error)))?,
            };
            if input.is_empty() {
                return Err(invalid(DecoderError::IncompleteInput));
            }
            input
        };
        offset += input.len();
        let eof = offset == length;
        loop {
            match decoder.next(&mut input, eof).map_err(invalid)? {
                DecoderStatus::Component(component) => consume(component).await?,
                DecoderStatus::NeedInput if input.is_empty() && !eof => break,
                DecoderStatus::Finished if input.is_empty() && eof => {
                    let system = match &decoder {
                        RequestDecoder::Messages(decoder) => decoder.system_location(),
                        _ => None,
                    };
                    decoder.finish().map_err(invalid)?;
                    return Ok(match source {
                        BodySource::Live(_) => RetainedRequest { length, system },
                        BodySource::Retained(body) => body,
                    });
                }
                _ => return Err(invalid(DecoderError::IncompleteInput)),
            }
        }
    }
}

async fn decode_system(
    connection: &mut Connection,
    system: AnthropicSystemLocation,
    mut consume: impl AsyncFnMut(TextRequestComponent<&str>) -> io::Result<()>,
) -> io::Result<()> {
    let range = system.value_range();
    let mut decoder = AnthropicSystemDecoder::default();
    let mut offset = range.start;
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    while offset < range.end {
        let mut input = connection
            .read_retained(offset, range.end - offset)
            .await
            .map_err(|error| io::Error::other(RetentionReadError(error)))?;
        if input.is_empty() {
            return Err(invalid(DecoderError::IncompleteInput));
        }
        offset += input.len();
        let eof = offset == range.end;
        match decoder.next(&mut input, eof).map_err(invalid)? {
            DecoderStatus::Component(component) if input.is_empty() && eof => {
                consume(component).await?;
                return decoder.finish().map_err(invalid);
            }
            DecoderStatus::NeedInput if input.is_empty() && !eof => {}
            _ => break,
        }
    }
    Err(invalid(DecoderError::IncompleteInput))
}

#[derive(Debug, thiserror::Error)]
#[error("request replay read failed")]
pub(super) struct RetentionReadError(#[source] io::Error);

use super::protocol::{RequestDecoder, RequestProtocol};
use super::request_scan::{NativeBody, SystemReplay, scan_request};
use super::response_string::ResponseString;
use crate::{Connection, router::RouterError};
use codec::{
    decoder::{Decoder, DecoderError, DecoderStatus},
    llm::text::{
        component::TextRequestComponent,
        protocol::{
            anthropic::request::AnthropicSystemDecoder, gemini::request::decode_instruction,
            openai_response::request::decode_instructions,
        },
    },
};
use http::{
    HeaderMap,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, EXPECT, TRANSFER_ENCODING},
};
use sec::{Mut, Read};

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
    system: Option<SystemReplay>,
    native: NativeBody,
}

impl RetainedRequest {
    pub(super) fn new(length: usize, system: Option<SystemReplay>) -> Self {
        Self {
            length,
            system,
            native: NativeBody::default(),
        }
    }

    fn with_native(mut self, native: NativeBody) -> Self {
        self.native = native;
        self
    }

    pub(super) fn native(&self) -> (usize, &NativeBody) {
        (self.length, &self.native)
    }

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
) -> Result<(), RouterError> {
    let protocol = protocol
        .as_ref()
        .ok_or(RouterError::State("request protocol missing"))?;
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
            .await
            .map_err(RouterError::ClientWrite)?;
    }

    match scan_request(&mut connection, protocol, length).await {
        Ok(metadata) => {
            *result = RequestDecode::Decoded {
                model: metadata.model,
                body: RetainedRequest::new(length, metadata.system).with_native(metadata.native),
                stream: metadata.stream,
                include_usage: metadata.include_usage,
            }
        }
        Err(RouterError::RetentionWrite(_)) => {
            *result = RequestDecode::Rejected(RequestRejection::Response(
                ResponseString::ServiceUnavailable,
            ));
        }
        Err(RouterError::RequestDecode(error)) => {
            let message = match error {
                DecoderError::InvalidInput(message)
                | DecoderError::Unsupported(message)
                | DecoderError::LimitExceeded(message) => message,
                DecoderError::IncompleteInput => "The request body is incomplete.",
                DecoderError::InvalidState => "The request body could not be decoded.",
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

pub(super) async fn decode_components(
    connection: &mut Connection,
    body: RetainedRequest,
    decoder: RequestDecoder<'_>,
    mut consume: impl AsyncFnMut(TextRequestComponent<&str>) -> Result<(), RouterError>,
) -> Result<(), RouterError> {
    let mut offset = 0;
    let RetainedRequest {
        length,
        system: mut pending_system,
        ..
    } = body;
    let (mut decoder, system_format) = match decoder {
        RequestDecoder::Responses(decoder) if body.has_system() => (
            RequestDecoder::Responses(decoder.with_replayed_instructions()),
            SystemFormat::Instructions,
        ),
        RequestDecoder::Gemini(decoder) if body.has_system() => (
            RequestDecoder::Gemini(decoder.with_replayed_instruction()),
            SystemFormat::GeminiInstruction,
        ),
        RequestDecoder::Messages(decoder) if body.has_system() => (
            RequestDecoder::Messages(decoder.with_replayed_system()),
            SystemFormat::Messages,
        ),
        decoder => (decoder, SystemFormat::Messages),
    };
    loop {
        // Only seek once the decoder has released the previous input slice.
        if let Some(system) = pending_system
            && system.messages_start == offset
        {
            match system_format {
                SystemFormat::Messages => {
                    decode_system(connection, system, &mut consume).await?;
                }
                SystemFormat::Instructions => {
                    decode_whole(connection, system, decode_instructions, &mut consume).await?;
                }
                SystemFormat::GeminiInstruction => {
                    decode_whole(connection, system, decode_instruction, &mut consume).await?;
                }
            }
            pending_system = None;
        }
        let end = pending_system.map_or(length, |system| system.messages_start);
        let remaining = end - offset;
        let mut input = if remaining == 0 {
            &[][..]
        } else {
            let input = connection
                .read_retained(offset, remaining)
                .await
                .map_err(RouterError::RetentionRead)?;
            if input.is_empty() {
                return Err(RouterError::RequestDecode(DecoderError::IncompleteInput));
            }
            input
        };
        offset += input.len();
        let eof = offset == length;
        loop {
            match decoder
                .next(&mut input, eof)
                .map_err(RouterError::RequestDecode)?
            {
                DecoderStatus::Component(component) => consume(component).await?,
                DecoderStatus::NeedInput if input.is_empty() && !eof => break,
                DecoderStatus::Finished if input.is_empty() && eof => {
                    return decoder.finish().map_err(RouterError::RequestDecode);
                }
                _ => return Err(RouterError::RequestDecode(DecoderError::IncompleteInput)),
            }
        }
    }
}

/// How the client protocol writes its system content.
#[derive(Clone, Copy)]
enum SystemFormat {
    Messages,
    Instructions,
    GeminiInstruction,
}

/// Decodes system content that needs its whole value at once.
async fn decode_whole(
    connection: &mut Connection,
    system: SystemReplay,
    decode: fn(&str) -> Result<Vec<TextRequestComponent>, DecoderError>,
    mut consume: impl AsyncFnMut(TextRequestComponent<&str>) -> Result<(), RouterError>,
) -> Result<(), RouterError> {
    let range = system.value_range();
    let mut source = Vec::with_capacity(range.len());
    while source.len() < range.len() {
        let input = connection
            .read_retained(range.start + source.len(), range.len() - source.len())
            .await
            .map_err(RouterError::RetentionRead)?;
        if input.is_empty() {
            return Err(RouterError::RequestDecode(DecoderError::IncompleteInput));
        }
        source.extend_from_slice(input);
    }
    let source = std::str::from_utf8(&source).map_err(|_| {
        RouterError::RequestDecode(DecoderError::InvalidInput("system content is not UTF-8"))
    })?;
    for component in decode(source).map_err(RouterError::RequestDecode)? {
        consume(component.borrowed()).await?;
    }
    Ok(())
}

async fn decode_system(
    connection: &mut Connection,
    system: SystemReplay,
    mut consume: impl AsyncFnMut(TextRequestComponent<&str>) -> Result<(), RouterError>,
) -> Result<(), RouterError> {
    let range = system.value_range();
    let mut decoder = AnthropicSystemDecoder::default();
    let mut offset = range.start;
    while offset < range.end {
        let mut input = connection
            .read_retained(offset, range.end - offset)
            .await
            .map_err(RouterError::RetentionRead)?;
        if input.is_empty() {
            return Err(RouterError::RequestDecode(DecoderError::IncompleteInput));
        }
        offset += input.len();
        let eof = offset == range.end;
        match decoder
            .next(&mut input, eof)
            .map_err(RouterError::RequestDecode)?
        {
            DecoderStatus::Component(component) if input.is_empty() && eof => {
                consume(component).await?;
                return decoder.finish().map_err(RouterError::RequestDecode);
            }
            DecoderStatus::NeedInput if input.is_empty() && !eof => {}
            _ => break,
        }
    }
    Err(RouterError::RequestDecode(DecoderError::IncompleteInput))
}

use super::protocol::{RequestDecoder, RequestProtocol};
use super::response_preset::ResponsePreset;
use crate::Connection;
use codec::{
    decoder::{Decoder, DecoderError, DecoderStatus},
    llm::text::component::TextRequestComponent,
};
use futures_util::io::AsyncReadExt;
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
    },
    Rejected(ResponsePreset),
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
            .write_all(ResponsePreset::Continue.as_bytes())
            .await
            .0?;
    }

    let mut model = None;
    match decode_components(
        &mut connection,
        protocol.request_decoder(),
        length,
        |component| {
            if let TextRequestComponent::Model(value) = component {
                model = Some(value.to_owned());
            }
        },
    )
    .await
    {
        Ok(()) => *result = RequestDecode::Decoded { model },
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            *result = RequestDecode::Rejected(ResponsePreset::BadRequest);
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

fn body_length(headers: &HeaderMap) -> Result<usize, ResponsePreset> {
    if headers.contains_key(TRANSFER_ENCODING) {
        return Err(ResponsePreset::BadRequest);
    }
    for (name, value, response) in [
        (
            CONTENT_ENCODING,
            "identity",
            ResponsePreset::UnsupportedMediaType,
        ),
        (EXPECT, "100-continue", ResponsePreset::ExpectationFailed),
    ] {
        let mut values = headers.get_all(name).iter();
        if let Some(header) = values.next()
            && (values.next().is_some()
                || !header.as_bytes().eq_ignore_ascii_case(value.as_bytes()))
        {
            return Err(response);
        }
    }
    let mut lengths = headers.get_all(CONTENT_LENGTH).iter();
    let length = lengths.next().ok_or(ResponsePreset::BadRequest)?.as_bytes();
    if lengths.next().is_some() || length.is_empty() || !length.iter().all(u8::is_ascii_digit) {
        return Err(ResponsePreset::BadRequest);
    }
    let length = std::str::from_utf8(length).map_err(|_| ResponsePreset::BadRequest)?;
    length
        .parse::<usize>()
        .ok()
        .filter(|&length| length <= MAX_BODY_BYTES)
        .ok_or(ResponsePreset::PayloadTooLarge)
}

async fn decode_components(
    connection: &mut Connection,
    mut decoder: RequestDecoder<'_>,
    mut remaining: usize,
    mut consume: impl FnMut(TextRequestComponent<&str>),
) -> io::Result<()> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let mut buffer = [0; 4096];
    loop {
        let limit = remaining.min(buffer.len());
        let size = if limit > 0 {
            let size = connection.read(&mut buffer[..limit]).await?;
            if size == 0 {
                return Err(invalid(DecoderError::IncompleteInput));
            }
            size
        } else {
            0
        };
        remaining -= size;
        let mut input = &buffer[..size];
        loop {
            match decoder.next(&mut input, remaining == 0).map_err(invalid)? {
                DecoderStatus::Component(component) => consume(component),
                DecoderStatus::NeedInput if input.is_empty() && remaining != 0 => break,
                DecoderStatus::Finished if input.is_empty() && remaining == 0 => {
                    return decoder.finish().map_err(invalid);
                }
                _ => return Err(invalid(DecoderError::IncompleteInput)),
            }
        }
    }
}

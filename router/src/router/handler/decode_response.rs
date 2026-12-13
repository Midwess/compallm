use super::response_string::ResponseString;
use codec::decoder::{Decoder, DecoderStatus};
use embedded_io_async::Read;
use reqwless::response::BodyReader;

pub(super) async fn read_body_chunk<B: Read>(
    body: &mut BodyReader<B>,
    buffer: &mut [u8],
) -> Result<usize, ResponseString> {
    let limit = match body {
        BodyReader::FixedLength(reader) => buffer.len().min(reader.remaining),
        _ => buffer.len(),
    };
    let count = body
        .read(&mut buffer[..limit])
        .await
        .map_err(|_| ResponseString::BadGateway)?;
    if count == 0 {
        match body {
            BodyReader::FixedLength(reader) if reader.remaining != 0 => {
                return Err(ResponseString::BadGateway);
            }
            BodyReader::Chunked(reader) if !reader.is_done() => {
                return Err(ResponseString::BadGateway);
            }
            _ => {}
        }
    }
    Ok(count)
}

pub(super) async fn decode<B: Read, D: Decoder + 'static>(
    upstream: &mut BodyReader<B>,
    buffer: &mut [u8],
    mut decoder: D,
    mut consume: impl for<'a> AsyncFnMut(D::Component<'a>) -> Result<(), ResponseString>,
) -> Result<(), ResponseString> {
    let bad_gateway = ResponseString::BadGateway;
    'body: loop {
        let count = read_body_chunk(upstream, buffer).await?;
        let eof = count == 0;
        let mut input = &buffer[..count];
        loop {
            match decoder.next(&mut input, eof).map_err(|_| bad_gateway)? {
                DecoderStatus::Component(component) => consume(component).await?,
                DecoderStatus::NeedInput if input.is_empty() && !eof => break,
                DecoderStatus::Finished => break 'body,
                DecoderStatus::NeedInput => return Err(bad_gateway),
            }
        }
    }
    decoder.finish().map_err(|_| bad_gateway)
}

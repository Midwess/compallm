use crate::router::RouterError;
use codec::decoder::{Decoder, DecoderStatus};
use embedded_io_async::Read;
use reqwless::response::BodyReader;

pub(super) async fn read_body_chunk<B: Read>(
    body: &mut BodyReader<B>,
    buffer: &mut [u8],
) -> Result<usize, RouterError> {
    let limit = match body {
        BodyReader::FixedLength(reader) => buffer.len().min(reader.remaining),
        _ => buffer.len(),
    };
    let count = body
        .read(&mut buffer[..limit])
        .await
        .map_err(RouterError::UpstreamBody)?;
    if count == 0 {
        match body {
            BodyReader::FixedLength(reader) if reader.remaining != 0 => {
                return Err(RouterError::InvalidUpstreamResponse("incomplete HTTP body"));
            }
            BodyReader::Chunked(reader) if !reader.is_done() => {
                return Err(RouterError::InvalidUpstreamResponse("incomplete HTTP body"));
            }
            _ => {}
        }
    }
    Ok(count)
}

pub(super) async fn decode<B: Read, D>(
    upstream: &mut BodyReader<B>,
    buffer: &mut [u8],
    mut decoder: D,
    mut consume: impl for<'a> AsyncFnMut(D::Component<'a>) -> Result<(), RouterError>,
) -> Result<(), RouterError>
where
    D: Decoder + 'static,
    D::Error: std::error::Error + Send + Sync + 'static,
{
    'body: loop {
        let count = read_body_chunk(upstream, buffer).await?;
        let eof = count == 0;
        let mut input = &buffer[..count];
        loop {
            match decoder
                .next(&mut input, eof)
                .map_err(|error| RouterError::ResponseDecode(Box::new(error)))?
            {
                DecoderStatus::Component(component) => consume(component).await?,
                DecoderStatus::NeedInput if input.is_empty() && !eof => break,
                DecoderStatus::Finished => break 'body,
                DecoderStatus::NeedInput => {
                    return Err(RouterError::InvalidUpstreamResponse(
                        "incomplete encoded response",
                    ));
                }
            }
        }
    }
    decoder
        .finish()
        .map_err(|error| RouterError::ResponseDecode(Box::new(error)))
}

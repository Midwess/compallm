use super::forward_response::ClientResponse;
use super::{
    decode_response::decode,
    select_response_codec::{ResponseDecoder, ResponseEncoder},
};
use crate::{connection::ChunkBuffer, router::RouterError};
use codec::{
    decoder::Decoder,
    encoder::{Encoder, EncoderError, EncoderStatus},
    llm::text::component::{ResponseUsage, SSETextResponseComponent, TextResponseComponent},
};
use embedded_io_async::Read;
use reqwless::response::BodyReader;

pub(super) async fn transcode<B: Read>(
    upstream: &mut BodyReader<B>,
    input: &mut [u8],
    decoder: ResponseDecoder,
    encoder: ResponseEncoder,
    buffer: &mut ChunkBuffer,
    target: &mut ClientResponse<'_>,
    mut on_usage: impl AsyncFnMut(ResponseUsage),
) -> Result<(), RouterError> {
    let mut encoder = match encoder {
        ResponseEncoder::ResponsesSse(_) => {
            return Err(RouterError::Unsupported("Responses SSE event adaptation"));
        }
        encoder => encoder,
    };
    match decoder {
        ResponseDecoder::ChatJson(decoder) => {
            transcode_json(
                upstream,
                input,
                decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
        ResponseDecoder::ResponsesJson(decoder) => {
            transcode_json(
                upstream,
                input,
                decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
        ResponseDecoder::MessagesJson(decoder) => {
            transcode_json(
                upstream,
                input,
                decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
        ResponseDecoder::GeminiJson(decoder) => {
            transcode_json(
                upstream,
                input,
                decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
        ResponseDecoder::ChatSse(decoder) => {
            transcode_sse(
                upstream,
                input,
                *decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
        ResponseDecoder::ResponsesSse(decoder) => {
            transcode_sse(
                upstream,
                input,
                *decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
        ResponseDecoder::MessagesSse(decoder) => {
            transcode_sse(
                upstream,
                input,
                *decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
        ResponseDecoder::GeminiSse(decoder) => {
            transcode_sse(
                upstream,
                input,
                *decoder,
                &mut encoder,
                buffer,
                target,
                &mut on_usage,
            )
            .await?
        }
    }
    finish(encoder).map_err(RouterError::ResponseEncode)
}

/// Transcodes a completed provider response into the client protocol.
async fn transcode_json<B: Read, D>(
    upstream: &mut BodyReader<B>,
    input: &mut [u8],
    decoder: D,
    encoder: &mut ResponseEncoder,
    buffer: &mut ChunkBuffer,
    target: &mut ClientResponse<'_>,
    on_usage: &mut impl AsyncFnMut(ResponseUsage),
) -> Result<(), RouterError>
where
    D: for<'a> Decoder<Component<'a> = TextResponseComponent<&'a str>> + 'static,
    D::Error: std::error::Error + Send + Sync + 'static,
{
    decode(
        upstream,
        input,
        decoder,
        async |component: TextResponseComponent<&str>| {
            if let TextResponseComponent::Usage(usage) = &component {
                on_usage(usage.clone().into_owned()).await;
            }
            write_component(encoder, Some(component), next_json, buffer, target).await
        },
    )
    .await?;
    write_component(encoder, None, next_json, buffer, target).await
}

/// Transcodes a streamed provider response into the client protocol.
async fn transcode_sse<B: Read, D>(
    upstream: &mut BodyReader<B>,
    input: &mut [u8],
    decoder: D,
    encoder: &mut ResponseEncoder,
    buffer: &mut ChunkBuffer,
    target: &mut ClientResponse<'_>,
    on_usage: &mut impl AsyncFnMut(ResponseUsage),
) -> Result<(), RouterError>
where
    D: for<'a> Decoder<Component<'a> = SSETextResponseComponent<&'a str>> + 'static,
    D::Error: std::error::Error + Send + Sync + 'static,
{
    decode(
        upstream,
        input,
        decoder,
        async |component: SSETextResponseComponent<&str>| {
            if let Some(usage) = component.usage() {
                on_usage(usage.clone().into_owned()).await;
            }
            write_component(encoder, Some(component), next_sse, buffer, target).await
        },
    )
    .await?;
    write_component(encoder, None, next_sse, buffer, target).await
}

/// A component of the provider response that the client protocol accepts.
trait ResponseComponent: Sized {
    /// Reports whether the component carries a provider error.
    fn is_error(&self) -> bool;
}

impl<S: AsRef<str>> ResponseComponent for TextResponseComponent<S> {
    fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }
}

impl<S: AsRef<str>> ResponseComponent for SSETextResponseComponent<S> {
    fn is_error(&self) -> bool {
        matches!(self, Self::Error { .. })
    }
}

/// Writes the next part of the client response.
type NextComponent<C> =
    fn(&mut ResponseEncoder, Option<&mut C>, &mut [u8]) -> Result<EncoderStatus, EncoderError>;

async fn write_component<C: ResponseComponent>(
    encoder: &mut ResponseEncoder,
    mut component: Option<C>,
    next: NextComponent<C>,
    buffer: &mut ChunkBuffer,
    target: &mut ClientResponse<'_>,
) -> Result<(), RouterError> {
    if component.as_ref().is_some_and(ResponseComponent::is_error) {
        return Err(RouterError::InvalidUpstreamResponse(
            "provider returned an error event",
        ));
    }
    loop {
        let status = next(encoder, component.as_mut(), buffer.payload())
            .map_err(RouterError::ResponseEncode)?;
        let (written, done) = match status {
            EncoderStatus::NeedOutput { written } if written != 0 => (written, false),
            EncoderStatus::ComponentFinished { written } if component.is_some() => (written, true),
            EncoderStatus::Finished { written } if component.is_none() => (written, true),
            _ => return Err(RouterError::ResponseEncode(EncoderError::InvalidState)),
        };
        if written != 0 {
            target.write_chunk(buffer.frame(written)).await?;
        }
        if done {
            return Ok(());
        }
    }
}

fn next_json(
    encoder: &mut ResponseEncoder,
    component: Option<&mut TextResponseComponent<&str>>,
    output: &mut [u8],
) -> Result<EncoderStatus, EncoderError> {
    match encoder {
        ResponseEncoder::ChatJson(e) => e.next(component, output),
        ResponseEncoder::ResponsesJson(e) => e.next(component, output),
        ResponseEncoder::MessagesJson(e) => e.next(component, output),
        ResponseEncoder::GeminiJson(e) => e.next(component, output),
        ResponseEncoder::OllamaJson(e) => e.next(component, output),
        _ => Err(EncoderError::Unsupported("response codec or stream mode")),
    }
}

fn next_sse(
    encoder: &mut ResponseEncoder,
    component: Option<&mut SSETextResponseComponent<&str>>,
    output: &mut [u8],
) -> Result<EncoderStatus, EncoderError> {
    match encoder {
        ResponseEncoder::ChatSse(e) => e.next(component, output),
        ResponseEncoder::MessagesSse(e) => e.next(component, output),
        ResponseEncoder::GeminiSse(e) => e.next(component, output),
        ResponseEncoder::OllamaNdjson(e) => e.next(component, output),
        _ => Err(EncoderError::Unsupported("response codec or stream mode")),
    }
}

fn finish(encoder: ResponseEncoder) -> Result<(), EncoderError> {
    match encoder {
        ResponseEncoder::ChatJson(e) => Encoder::<TextResponseComponent<&str>>::finish(e),
        ResponseEncoder::ChatSse(e) => Encoder::<SSETextResponseComponent<&str>>::finish(e),
        ResponseEncoder::ResponsesJson(e) => Encoder::<TextResponseComponent<&str>>::finish(e),
        ResponseEncoder::MessagesJson(e) => Encoder::<TextResponseComponent<&str>>::finish(e),
        ResponseEncoder::MessagesSse(e) => Encoder::<SSETextResponseComponent<&str>>::finish(e),
        ResponseEncoder::GeminiJson(e) => Encoder::<TextResponseComponent<&str>>::finish(e),
        ResponseEncoder::GeminiSse(e) => Encoder::<SSETextResponseComponent<&str>>::finish(e),
        ResponseEncoder::OllamaJson(e) => Encoder::<TextResponseComponent<&str>>::finish(e),
        ResponseEncoder::OllamaNdjson(e) => Encoder::<SSETextResponseComponent<&str>>::finish(e),
        ResponseEncoder::ResponsesSse(_) => {
            Err(EncoderError::Unsupported("Responses SSE event adaptation"))
        }
    }
}

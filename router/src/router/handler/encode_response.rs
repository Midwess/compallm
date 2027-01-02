use super::forward_response::ClientResponse;
use super::{
    decode_response::decode,
    select_response_codec::{DocumentEncoder, ResponseDecoder, ResponseEncoder, StreamEncoder},
};
use crate::{connection::ChunkBuffer, router::RouterError};
use codec::{
    decoder::Decoder,
    encoder::{Encoder, EncoderError, EncoderStatus},
    llm::text::{
        component::{ResponseUsage, SSETextResponseComponent, TextResponseComponent},
        response::CompletedResponse,
    },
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
    on_usage: impl AsyncFnMut(ResponseUsage),
) -> Result<(), RouterError> {
    let client = Client { buffer, target };
    let source = Upstream {
        body: upstream,
        input,
        on_usage,
    };
    match decoder {
        ResponseDecoder::ChatJson(decoder) => source.document(decoder, encoder, client).await,
        ResponseDecoder::ResponsesJson(decoder) => source.document(decoder, encoder, client).await,
        ResponseDecoder::MessagesJson(decoder) => source.document(decoder, encoder, client).await,
        ResponseDecoder::GeminiJson(decoder) => source.document(decoder, encoder, client).await,
        ResponseDecoder::ChatSse(decoder) => source.stream(*decoder, encoder, client).await,
        ResponseDecoder::ResponsesSse(decoder) => source.stream(*decoder, encoder, client).await,
        ResponseDecoder::MessagesSse(decoder) => source.stream(*decoder, encoder, client).await,
        ResponseDecoder::GeminiSse(decoder) => source.stream(*decoder, encoder, client).await,
    }
}

struct Upstream<'a, B: Read, F> {
    body: &'a mut BodyReader<B>,
    input: &'a mut [u8],
    on_usage: F,
}

impl<B: Read, F: AsyncFnMut(ResponseUsage)> Upstream<'_, B, F> {
    /// Transcodes a completed provider response into the client protocol.
    async fn document<D>(
        mut self,
        decoder: D,
        encoder: ResponseEncoder,
        mut client: Client<'_, '_>,
    ) -> Result<(), RouterError>
    where
        D: for<'a> Decoder<Component<'a> = TextResponseComponent<&'a str>> + 'static,
        D::Error: std::error::Error + Send + Sync + 'static,
    {
        let on_usage = &mut self.on_usage;
        match encoder {
            ResponseEncoder::Document(mut encoder) => {
                decode(
                    self.body,
                    self.input,
                    decoder,
                    async |mut component: TextResponseComponent<&str>| {
                        reject_error(matches!(component, TextResponseComponent::Error(_)))?;
                        if let TextResponseComponent::Usage(usage) = &component {
                            on_usage(usage.clone().into_owned()).await;
                        }
                        client.write(&mut encoder, Some(&mut component)).await
                    },
                )
                .await?;
                client.end::<TextResponseComponent<&str>>(encoder).await
            }
            // The provider did not stream, but the client asked for a stream.
            ResponseEncoder::Stream(mut encoder) => {
                let mut response = CompletedResponse::default();
                decode(
                    self.body,
                    self.input,
                    decoder,
                    async |component: TextResponseComponent<&str>| {
                        reject_error(matches!(component, TextResponseComponent::Error(_)))?;
                        if let TextResponseComponent::Usage(usage) = &component {
                            on_usage(usage.clone().into_owned()).await;
                        }
                        response
                            .push(&component)
                            .map_err(RouterError::ResponseEncode)
                    },
                )
                .await?;
                let components = response
                    .into_stream()
                    .map_err(RouterError::ResponseEncode)?;
                for mut component in components {
                    client.write(&mut encoder, Some(&mut component)).await?;
                }
                client.end::<SSETextResponseComponent>(encoder).await
            }
        }
    }

    /// Transcodes a streamed provider response into the client protocol.
    async fn stream<D>(
        mut self,
        decoder: D,
        encoder: ResponseEncoder,
        mut client: Client<'_, '_>,
    ) -> Result<(), RouterError>
    where
        D: for<'a> Decoder<Component<'a> = SSETextResponseComponent<&'a str>> + 'static,
        D::Error: std::error::Error + Send + Sync + 'static,
    {
        let on_usage = &mut self.on_usage;
        match encoder {
            ResponseEncoder::Stream(mut encoder) => {
                decode(
                    self.body,
                    self.input,
                    decoder,
                    async |mut component: SSETextResponseComponent<&str>| {
                        reject_error(component.error().is_some())?;
                        if let Some(usage) = component.usage() {
                            on_usage(usage.clone().into_owned()).await;
                        }
                        client.write(&mut encoder, Some(&mut component)).await
                    },
                )
                .await?;
                client.end::<SSETextResponseComponent<&str>>(encoder).await
            }
            // The provider streamed, but the client asked for one document.
            ResponseEncoder::Document(mut encoder) => {
                let mut response = CompletedResponse::default();
                decode(
                    self.body,
                    self.input,
                    decoder,
                    async |component: SSETextResponseComponent<&str>| {
                        reject_error(component.error().is_some())?;
                        if let Some(usage) = component.usage() {
                            on_usage(usage.clone().into_owned()).await;
                        }
                        response
                            .push_delta(&component)
                            .map_err(RouterError::ResponseEncode)
                    },
                )
                .await?;
                for mut component in response.into_components() {
                    client.write(&mut encoder, Some(&mut component)).await?;
                }
                client.end::<TextResponseComponent>(encoder).await
            }
        }
    }
}

fn reject_error(error: bool) -> Result<(), RouterError> {
    if error {
        Err(RouterError::InvalidUpstreamResponse(
            "provider returned an error event",
        ))
    } else {
        Ok(())
    }
}

struct Client<'a, 'target> {
    buffer: &'a mut ChunkBuffer,
    target: &'a mut ClientResponse<'target>,
}

impl Client<'_, '_> {
    /// Writes one component, or the ending for `None`.
    async fn write<C>(
        &mut self,
        encoder: &mut impl Encoder<C, Error = EncoderError>,
        mut component: Option<&mut C>,
    ) -> Result<(), RouterError> {
        loop {
            let status = encoder
                .next(component.as_deref_mut(), self.buffer.payload())
                .map_err(RouterError::ResponseEncode)?;
            let (written, done) = match status {
                EncoderStatus::NeedOutput { written } if written != 0 => (written, false),
                EncoderStatus::ComponentFinished { written } if component.is_some() => {
                    (written, true)
                }
                EncoderStatus::Finished { written } if component.is_none() => (written, true),
                _ => return Err(RouterError::ResponseEncode(EncoderError::InvalidState)),
            };
            if written != 0 {
                self.target.write_chunk(self.buffer.frame(written)).await?;
            }
            if done {
                return Ok(());
            }
        }
    }

    async fn end<C>(
        &mut self,
        mut encoder: impl Encoder<C, Error = EncoderError>,
    ) -> Result<(), RouterError> {
        self.write(&mut encoder, None).await?;
        encoder.finish().map_err(RouterError::ResponseEncode)
    }
}

impl<S: AsRef<str> + Clone> Encoder<TextResponseComponent<S>> for DocumentEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut TextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        match self {
            Self::Chat(encoder) => encoder.next(component, output),
            Self::Responses(encoder) => encoder.next(component, output),
            Self::Messages(encoder) => encoder.next(component, output),
            Self::Gemini(encoder) => encoder.next(component, output),
            Self::Ollama(encoder) => encoder.next(component, output),
        }
    }

    fn finish(self) -> Result<(), EncoderError> {
        type C<S> = TextResponseComponent<S>;
        match self {
            Self::Chat(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Responses(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Messages(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Gemini(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Ollama(encoder) => Encoder::<C<S>>::finish(*encoder),
        }
    }
}

impl<S: AsRef<str>> Encoder<SSETextResponseComponent<S>> for StreamEncoder {
    type Error = EncoderError;

    fn next(
        &mut self,
        component: Option<&mut SSETextResponseComponent<S>>,
        output: &mut [u8],
    ) -> Result<EncoderStatus, EncoderError> {
        match self {
            Self::Chat(encoder) => encoder.next(component, output),
            Self::Responses(encoder) => encoder.next(component, output),
            Self::Messages(encoder) => encoder.next(component, output),
            Self::Gemini(encoder) => encoder.next(component, output),
            Self::Ollama(encoder) => encoder.next(component, output),
        }
    }

    fn finish(self) -> Result<(), EncoderError> {
        type C<S> = SSETextResponseComponent<S>;
        match self {
            Self::Chat(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Responses(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Messages(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Gemini(encoder) => Encoder::<C<S>>::finish(*encoder),
            Self::Ollama(encoder) => Encoder::<C<S>>::finish(*encoder),
        }
    }
}

use super::forward_request::UpstreamSocket;
use super::select_provider::RequestEncoder;
use super::select_provider::SelectedProvider;
use super::{
    decode_request::{RetainedRequest, decode_components},
    protocol::RequestProtocol,
};
use crate::{Connection, IO_BUFFER_BYTES, connection::ChunkBuffer, router::RouterError};
use codec::{
    encoder::{Encoder, EncoderStatus},
    llm::text::{component::TextRequestComponent, protocol::copenai::request::RequestEncodeError},
};
use embedded_io_async::Write;

async fn encode_from(
    connection: &mut Connection,
    body: RetainedRequest,
    source_protocol: &RequestProtocol,
    mut encoder: RequestEncoder<'_>,
    upstream_model: &str,
    buffer: &mut ChunkBuffer,
    target: &mut UpstreamSocket,
) -> Result<(), RouterError> {
    let mut remaining_output = 64 * 1024 * 1024;
    let mut pending = 0;
    if body.has_system() {
        let mut model = TextRequestComponent::Model(upstream_model);
        write_component(
            &mut encoder,
            Some(&mut model),
            &mut remaining_output,
            &mut pending,
            buffer,
            target,
        )
        .await?;
    }
    decode_components(
        connection,
        body,
        source_protocol.request_decoder(),
        async |mut component| {
            if let TextRequestComponent::Model(model) = &mut component {
                if body.has_system() {
                    return Ok(());
                }
                *model = upstream_model;
            }
            write_component(
                &mut encoder,
                Some(&mut component),
                &mut remaining_output,
                &mut pending,
                buffer,
                target,
            )
            .await
        },
    )
    .await?;
    if source_protocol.stream_action() {
        let mut stream = TextRequestComponent::Stream(true);
        write_component(
            &mut encoder,
            Some(&mut stream),
            &mut remaining_output,
            &mut pending,
            buffer,
            target,
        )
        .await?;
    }
    write_component(
        &mut encoder,
        None,
        &mut remaining_output,
        &mut pending,
        buffer,
        target,
    )
    .await?;
    encoder.finish().map_err(RouterError::RequestEncode)?;
    if pending != 0 {
        write_chunk(buffer, pending, target).await?;
    }
    Ok(())
}

async fn write_component(
    encoder: &mut RequestEncoder<'_>,
    mut component: Option<&mut TextRequestComponent<&str>>,
    remaining_output: &mut usize,
    pending: &mut usize,
    buffer: &mut ChunkBuffer,
    target: &mut UpstreamSocket,
) -> Result<(), RouterError> {
    loop {
        let status = encoder
            .next(component.as_deref_mut(), &mut buffer.payload()[*pending..])
            .map_err(RouterError::RequestEncode)?;
        let (written, done) = match status {
            EncoderStatus::NeedOutput { written } if written != 0 || *pending != 0 => {
                (written, false)
            }
            EncoderStatus::ComponentFinished { written } if component.is_some() => (written, true),
            EncoderStatus::Finished { written } if component.is_none() => (written, true),
            _ => return Err(RouterError::RequestEncode(RequestEncodeError::InvalidState)),
        };
        *remaining_output = remaining_output
            .checked_sub(written)
            .ok_or(RouterError::RequestTooLarge)?;
        *pending += written;
        if !done || *pending == IO_BUFFER_BYTES {
            write_chunk(buffer, *pending, target).await?;
            *pending = 0;
        }
        if done {
            return Ok(());
        }
    }
}

async fn write_chunk(
    buffer: &mut ChunkBuffer,
    length: usize,
    target: &mut UpstreamSocket,
) -> Result<(), RouterError> {
    target
        .write_all(buffer.frame(length))
        .await
        .map_err(RouterError::UpstreamWrite)
}

pub(super) async fn encode_selected_request(
    connection: &mut Connection,
    body: RetainedRequest,
    protocol: &RequestProtocol,
    selected: &mut SelectedProvider,
    buffer: &mut ChunkBuffer,
    target: &mut UpstreamSocket,
) -> Result<(), RouterError> {
    connection
        .flush_retention()
        .await
        .map_err(RouterError::RetentionWrite)?;
    let encoder = selected
        .encoder
        .take()
        .ok_or(RouterError::State("request encoder missing"))?;
    let upstream_model = &selected.target.model;
    encode_from(
        connection,
        body,
        protocol,
        encoder,
        upstream_model,
        buffer,
        target,
    )
    .await
}

#[cfg(test)]
#[path = "../../../tests/anthropic_request/mod.rs"]
mod tests;

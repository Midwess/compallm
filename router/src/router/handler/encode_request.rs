use super::forward_request::UpstreamSocket;
use super::select_provider::RequestEncoder;
use super::{
    decode_request::{RetainedRequest, RetentionReadError, decode_components},
    protocol::RequestProtocol,
};
use super::{response_string::ResponseString, select_provider::SelectedProvider};
use crate::{Connection, IO_BUFFER_BYTES, connection::ChunkBuffer};
use codec::{
    encoder::{Encoder, EncoderStatus},
    llm::text::component::TextRequestComponent,
};
use embedded_io_async::Write;
use std::io;

async fn encode_from(
    connection: &mut Connection,
    body: RetainedRequest,
    source_protocol: &RequestProtocol,
    mut encoder: RequestEncoder<'_>,
    upstream_model: &str,
    buffer: &mut ChunkBuffer,
    target: &mut UpstreamSocket,
) -> io::Result<()> {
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
    encoder.finish().map_err(io::Error::other)?;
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
) -> io::Result<()> {
    loop {
        let status = encoder
            .next(component.as_deref_mut(), &mut buffer.payload()[*pending..])
            .map_err(io::Error::other)?;
        let (written, done) = match status {
            EncoderStatus::NeedOutput { written } if written != 0 || *pending != 0 => {
                (written, false)
            }
            EncoderStatus::ComponentFinished { written } if component.is_some() => (written, true),
            EncoderStatus::Finished { written } if component.is_none() => (written, true),
            _ => return Err(io::Error::other("request encoder did not make progress")),
        };
        *remaining_output = remaining_output
            .checked_sub(written)
            .ok_or(io::ErrorKind::FileTooLarge)?;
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
) -> io::Result<()> {
    target
        .write_all(buffer.frame(length))
        .await
        .map_err(|_| io::ErrorKind::BrokenPipe.into())
}

pub(super) async fn encode_selected_request(
    connection: &mut Connection,
    body: RetainedRequest,
    protocol: &RequestProtocol,
    selected: &mut SelectedProvider,
    buffer: &mut ChunkBuffer,
    target: &mut UpstreamSocket,
) -> Result<(), ResponseString> {
    connection
        .flush_retention()
        .await
        .map_err(|_| ResponseString::ServiceUnavailable)?;
    let encoder = selected
        .encoder
        .take()
        .ok_or(ResponseString::ServiceUnavailable)?;
    let upstream_model = &selected.target.model;
    let result = encode_from(
        connection,
        body,
        protocol,
        encoder,
        upstream_model,
        buffer,
        target,
    )
    .await;
    result.map_err(|error| match error.kind() {
        _ if error
            .get_ref()
            .is_some_and(|source| source.is::<RetentionReadError>()) =>
        {
            ResponseString::ServiceUnavailable
        }
        io::ErrorKind::FileTooLarge => ResponseString::PayloadTooLarge,
        io::ErrorKind::BrokenPipe => ResponseString::BadGateway,
        _ => ResponseString::BadRequest,
    })
}

#[cfg(test)]
#[path = "../../../tests/anthropic_request/mod.rs"]
mod tests;

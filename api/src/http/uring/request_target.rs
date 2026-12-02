use router::connection::{RING_BUFFER_BYTES, RingBuffers, RingChunk};
use std::{io, net::Shutdown};
use tokio_uring::net::TcpStream;

const MAX_REQUEST_LINE_BYTES: usize = 128 * 1024;

pub(super) enum Target {
    Axum(TcpStream, Prefix),
    Llm(TcpStream, Prefix),
}

pub(super) enum Prefix {
    Ring(RingChunk),
    Accumulated(Vec<u8>),
}

impl AsRef<[u8]> for Prefix {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Ring(chunk) => chunk.as_ref(),
            Self::Accumulated(bytes) => bytes,
        }
    }
}

impl Prefix {
    fn into_vec(self) -> Vec<u8> {
        match self {
            Self::Ring(chunk) => chunk.as_ref().to_vec(),
            Self::Accumulated(bytes) => bytes,
        }
    }
}

struct Pending(Option<TcpStream>);

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(socket) = &self.0 {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

pub(super) async fn inspect(socket: TcpStream, buffers: &RingBuffers) -> io::Result<Target> {
    let mut pending = Pending(Some(socket));
    let (is_llm, prefix) =
        read_target(pending.0.as_ref().expect("request socket"), buffers).await?;
    let socket = pending.0.take().expect("inspected request socket");
    Ok(if is_llm {
        Target::Llm(socket, prefix)
    } else {
        Target::Axum(socket, prefix)
    })
}

async fn read_target(socket: &TcpStream, buffers: &RingBuffers) -> io::Result<(bool, Prefix)> {
    let mut prefix = Prefix::Ring(buffers.read(socket, RING_BUFFER_BYTES).await?);
    let mut line_start = 0;
    let mut scan = 0;
    loop {
        let bytes = prefix.as_ref();
        for (offset, &byte) in bytes[scan..].iter().enumerate() {
            if byte == b'\n' {
                let end = scan + offset + 1;
                let line = &bytes[line_start..end];
                if line == b"\r\n" || line == b"\n" {
                    line_start = end;
                    continue;
                }
                let mut request = httparse::Request::new(&mut []);
                return Ok((
                    request.parse(line).is_ok() && request.path.is_some_and(router::is_llm_target),
                    prefix,
                ));
            }
        }
        scan = bytes.len();
        let limit = (MAX_REQUEST_LINE_BYTES - scan).min(RING_BUFFER_BYTES);
        if limit == 0 || scan == 0 {
            return Ok((false, prefix));
        }
        let mut accumulated = prefix.into_vec();
        let bytes = buffers.read(socket, limit).await?;
        if bytes.as_ref().is_empty() {
            return Ok((false, Prefix::Accumulated(accumulated)));
        }
        accumulated.extend_from_slice(bytes.as_ref());
        prefix = Prefix::Accumulated(accumulated);
    }
}

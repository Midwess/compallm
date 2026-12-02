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
        while let Some(offset) = memchr::memchr(b'\n', &bytes[scan..]) {
            scan += offset + 1;
            let line = &bytes[line_start..scan];
            if matches!(line, b"\r\n" | b"\n") {
                line_start = scan;
                continue;
            }
            let mut request = httparse::Request::new(&mut []);
            return Ok((
                request.parse(line).is_ok() && request.path.is_some_and(router::is_llm_target),
                prefix,
            ));
        }
        scan = bytes.len();
        let limit = (MAX_REQUEST_LINE_BYTES - scan).min(RING_BUFFER_BYTES);
        if limit == 0 || scan == 0 {
            return Ok((false, prefix));
        }
        let next = buffers.read(socket, limit).await?;
        let next_bytes = next.as_ref();
        if next_bytes.is_empty() {
            return Ok((false, prefix));
        }
        let mut accumulated = match prefix {
            Prefix::Ring(chunk) => {
                let first = chunk.as_ref();
                let mut bytes = Vec::with_capacity(first.len() + next_bytes.len());
                bytes.extend_from_slice(first);
                bytes
            }
            Prefix::Accumulated(bytes) => bytes,
        };
        accumulated.extend_from_slice(next_bytes);
        prefix = Prefix::Accumulated(accumulated);
    }
}

use http::{HeaderMap, HeaderName, HeaderValue, Method};
use router::connection::{RING_BUFFER_BYTES, RingBuffers, RingChunk};
use std::{io, net::Shutdown};
use tokio_uring::net::TcpStream;

const MAX_HEAD_BYTES: usize = 128 * 1024;
const MAX_FIELDS: usize = 64;

pub(super) enum Target {
    Http(TcpStream, Prefix),
    Llm {
        socket: TcpStream,
        prefix: Prefix,
        body_start: usize,
        method: Method,
        url: String,
        headers: HeaderMap,
    },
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
    let socket = pending.0.as_ref().expect("request socket");
    let mut prefix = Prefix::Ring(buffers.read(socket, RING_BUFFER_BYTES).await?);

    let mut start = 0;
    while let Some(end) = read_line(socket, buffers, &mut prefix, start).await? {
        let line = &prefix.as_ref()[start..end];
        if matches!(line, b"\r\n" | b"\n") {
            start = end;
            continue;
        }
        let mut request = httparse::Request::new(&mut []);
        if request.parse(line).is_ok()
            && let Some(url) = request.path.filter(|url| router::is_llm_target(url))
            && let Some(method) = request.method
        {
            let method = Method::from_bytes(method.as_bytes()).map_err(invalid_head)?;
            let url = url.to_owned();
            let mut start = end;
            while let Some(line_end) = read_line(socket, buffers, &mut prefix, start).await? {
                if matches!(&prefix.as_ref()[start..line_end], b"\r\n" | b"\n") {
                    let headers = parse_headers(&prefix.as_ref()[end..line_end])?;
                    return Ok(Target::Llm {
                        socket: pending.0.take().expect("inspected request socket"),
                        prefix,
                        body_start: line_end,
                        method,
                        url,
                        headers,
                    });
                }
                start = line_end;
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete or oversized request head",
            ));
        }
        break;
    }
    Ok(Target::Http(
        pending.0.take().expect("inspected request socket"),
        prefix,
    ))
}

async fn read_line(
    socket: &TcpStream,
    buffers: &RingBuffers,
    prefix: &mut Prefix,
    mut scan: usize,
) -> io::Result<Option<usize>> {
    loop {
        let bytes = prefix.as_ref();
        if let Some(offset) = memchr::memchr(b'\n', &bytes[scan..]) {
            return Ok(Some(scan + offset + 1));
        }
        scan = bytes.len();
        let limit = (MAX_HEAD_BYTES - scan).min(RING_BUFFER_BYTES);
        if limit == 0 || scan == 0 {
            return Ok(None);
        }
        let next = buffers.read(socket, limit).await?;
        let next_bytes = next.as_ref();
        if next_bytes.is_empty() {
            return Ok(None);
        }
        match prefix {
            Prefix::Ring(chunk) => {
                let first = chunk.as_ref();
                let mut bytes = Vec::with_capacity(first.len() + next_bytes.len());
                bytes.extend_from_slice(first);
                bytes.extend_from_slice(next_bytes);
                *prefix = Prefix::Accumulated(bytes);
            }
            Prefix::Accumulated(bytes) => bytes.extend_from_slice(next_bytes),
        }
    }
}

fn parse_headers(bytes: &[u8]) -> io::Result<HeaderMap> {
    let mut fields = [httparse::EMPTY_HEADER; MAX_FIELDS];
    let httparse::Status::Complete((_, fields)) =
        httparse::parse_headers(bytes, &mut fields).map_err(invalid_head)?
    else {
        return Err(io::ErrorKind::UnexpectedEof.into());
    };
    let mut headers = HeaderMap::with_capacity(fields.len());
    for field in fields {
        headers.append(
            HeaderName::from_bytes(field.name.as_bytes()).map_err(invalid_head)?,
            HeaderValue::from_bytes(field.value).map_err(invalid_head)?,
        );
    }
    Ok(headers)
}

fn invalid_head(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

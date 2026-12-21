use http::{HeaderMap, HeaderName, HeaderValue, Method};
use router::IO_BUFFER_BYTES;
use std::io;
use tokio::{io::AsyncReadExt, net::TcpStream};

const MAX_HEAD_BYTES: usize = 128 * 1024;
const MAX_FIELDS: usize = 64;

pub(super) enum Target {
    Http(TcpStream, Vec<u8>),
    Llm {
        socket: TcpStream,
        prefix: Vec<u8>,
        body_start: usize,
        method: Method,
        url: String,
        headers: HeaderMap,
    },
}

pub(super) async fn inspect(mut socket: TcpStream) -> io::Result<Target> {
    let mut prefix = Vec::with_capacity(IO_BUFFER_BYTES);

    let mut start = 0;
    while let Some(end) = read_line(&mut socket, &mut prefix, start).await? {
        let line = &prefix[start..end];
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
            while let Some(line_end) = read_line(&mut socket, &mut prefix, start).await? {
                if matches!(&prefix[start..line_end], b"\r\n" | b"\n") {
                    let headers = parse_headers(&prefix[end..line_end])?;
                    return Ok(Target::Llm {
                        socket,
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
    Ok(Target::Http(socket, prefix))
}

async fn read_line(
    socket: &mut TcpStream,
    prefix: &mut Vec<u8>,
    mut scan: usize,
) -> io::Result<Option<usize>> {
    loop {
        if let Some(offset) = memchr::memchr(b'\n', &prefix[scan..]) {
            return Ok(Some(scan + offset + 1));
        }
        scan = prefix.len();
        let limit = (MAX_HEAD_BYTES - scan).min(IO_BUFFER_BYTES);
        if limit == 0 {
            return Ok(None);
        }
        if prefix.len() == prefix.capacity() {
            prefix.reserve(limit);
        }
        if (&mut *socket).take(limit as u64).read_buf(prefix).await? == 0 {
            return Ok(None);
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

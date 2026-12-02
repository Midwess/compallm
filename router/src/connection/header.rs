use super::buffer::Buffer;
use futures_io::AsyncRead;
use futures_util::io::AsyncReadExt;
use smallvec::SmallVec;
use std::{io, mem::MaybeUninit, ops::Range};

const MAX_FIELDS: usize = 64;
const MAX_HEADER_BYTES: usize = 128 * 1024;
const PREVIEW_CHUNK: usize = 4096;
type HeaderRanges = (Range<usize>, Range<usize>);

/// A cached HTTP/1 request head. Header values retain their original bytes.
pub struct RequestHeader {
    preview: Buffer,
    len: usize,
    target: Option<Range<usize>>,
    parsed: Option<ParsedHeader>,
}

impl RequestHeader {
    pub(super) fn new(preview: Buffer) -> Self {
        let len = preview.bytes.len();
        Self {
            preview,
            len,
            target: None,
            parsed: None,
        }
    }

    pub fn method(&self) -> &str {
        self.text(self.parsed().method.clone())
    }

    pub fn version(&self) -> u8 {
        self.parsed().version
    }

    pub fn fields(&self) -> impl ExactSizeIterator<Item = (&str, &[u8])> + '_ {
        self.parsed()
            .fields
            .iter()
            .map(|(name, value)| (self.text(name.clone()), &self.bytes()[value.clone()]))
    }

    pub(super) fn url(&self) -> Option<&str> {
        self.target.clone().map(|target| self.text(target))
    }

    pub(super) fn cached(&self) -> Option<&Self> {
        self.parsed.as_ref().map(|_| self)
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.preview.bytes[..self.len]
    }

    pub(super) async fn read_url(
        &mut self,
        reader: &mut (impl AsyncRead + Unpin),
        delivered_bytes: bool,
    ) -> io::Result<&str> {
        if self.target.is_none() {
            let end = self.preview_until(reader, b"\r\n", delivered_bytes).await?;
            let line = &self.bytes()[..end];
            let mut request = httparse::Request::new(&mut []);
            request.parse(line).map_err(invalid_header)?;
            required(request.version)?;
            self.target = Some(range(line, required(request.path)?.as_bytes()));
        }
        self.url().ok_or_else(incomplete_line)
    }

    pub(super) async fn read_header(
        &mut self,
        reader: &mut (impl AsyncRead + Unpin),
        delivered_bytes: bool,
    ) -> io::Result<&Self> {
        if self.parsed.is_none() {
            let end = self
                .preview_until(reader, b"\r\n\r\n", delivered_bytes)
                .await?;
            let (target, parsed) = ParsedHeader::parse(&self.bytes()[..end])?;
            self.target = Some(target);
            self.parsed = Some(parsed);
        }
        Ok(self)
    }

    async fn preview_until(
        &mut self,
        reader: &mut (impl AsyncRead + Unpin),
        delimiter: &[u8],
        delivered_bytes: bool,
    ) -> io::Result<usize> {
        if delivered_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "request metadata must be read before consuming the stream",
            ));
        }

        let mut search_from = 0;
        loop {
            let limit = self.len.min(MAX_HEADER_BYTES);
            if let Some(index) = memchr::memmem::find(&self.bytes()[search_from..limit], delimiter)
            {
                return Ok(search_from + index + delimiter.len());
            }
            if self.len >= MAX_HEADER_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "request header too large",
                ));
            }
            search_from = self.len.saturating_sub(delimiter.len() - 1);
            if self.len == self.preview.bytes.len() {
                self.preview
                    .resize((self.len + PREVIEW_CHUNK).min(MAX_HEADER_BYTES));
            }
            let count = reader.read(&mut self.preview.bytes[self.len..]).await?;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.len += count;
        }
    }

    fn parsed(&self) -> &ParsedHeader {
        self.parsed.as_ref().expect("complete request head")
    }

    fn text(&self, range: Range<usize>) -> &str {
        // SAFETY: These ranges come from httparse string slices. Preview reads only append bytes.
        unsafe { std::str::from_utf8_unchecked(&self.bytes()[range]) }
    }
}

struct ParsedHeader {
    method: Range<usize>,
    version: u8,
    fields: SmallVec<[HeaderRanges; 8]>,
}

impl ParsedHeader {
    fn parse(bytes: &[u8]) -> io::Result<(Range<usize>, Self)> {
        let mut fields = [MaybeUninit::uninit(); MAX_FIELDS];
        let mut request = httparse::Request::new(&mut []);
        if request
            .parse_with_uninit_headers(bytes, &mut fields)
            .map_err(invalid_header)?
            .is_partial()
        {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let target = range(bytes, required(request.path)?.as_bytes());
        let method = range(bytes, required(request.method)?.as_bytes());
        let version = required(request.version)?;
        let fields = request
            .headers
            .iter()
            .map(|field| {
                (
                    range(bytes, field.name.as_bytes()),
                    range(bytes, field.value),
                )
            })
            .collect();
        Ok((
            target,
            Self {
                method,
                version,
                fields,
            },
        ))
    }
}

fn range(bytes: &[u8], value: &[u8]) -> Range<usize> {
    if value.is_empty() {
        return 0..0;
    }
    let start = value.as_ptr().addr() - bytes.as_ptr().addr();
    start..start + value.len()
}

fn required<T>(value: Option<T>) -> io::Result<T> {
    value.ok_or_else(incomplete_line)
}

fn incomplete_line() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "incomplete request line")
}

fn invalid_header(error: httparse::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

use super::request_target::Prefix;
use reusable_box_future::ReusableLocalBoxFuture;
use router::connection::{RING_BUFFER_BYTES, RingBuffers, RingChunk};
use std::{
    io::{self, IoSlice},
    net::Shutdown,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_uring::net::TcpStream;

const MAX_WRITE_BYTES: usize = 64 * 1024;

pub(in crate::http) struct UringStream {
    socket: Rc<TcpStream>,
    buffers: RingBuffers,
    read: Option<ReusableLocalBoxFuture<io::Result<RingChunk>>>,
    write: Option<ReusableLocalBoxFuture<io::Result<()>>>,
    input: Input,
    writing: bool,
}

enum Input {
    Idle,
    Reading,
    Buffered { bytes: Prefix, offset: usize },
    Eof,
}

impl UringStream {
    pub(in crate::http) fn new(socket: TcpStream, buffers: RingBuffers) -> Self {
        Self {
            socket: Rc::new(socket),
            buffers,
            read: None,
            write: None,
            input: Input::Idle,
            writing: false,
        }
    }

    pub(super) fn with_prefix(mut self, prefix: Prefix) -> Self {
        if !prefix.as_ref().is_empty() {
            self.input = Input::Buffered {
                bytes: prefix,
                offset: 0,
            };
        }
        self
    }
}

impl AsyncRead for UringStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        target: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if target.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }

        if matches!(self.input, Input::Idle) {
            let socket = Rc::clone(&self.socket);
            let buffers = self.buffers.clone();
            let operation = async move { buffers.read(&socket, RING_BUFFER_BYTES).await };
            match &mut self.read {
                Some(read) => read.set(operation),
                None => self.read = Some(ReusableLocalBoxFuture::new(operation)),
            }
            self.input = Input::Reading;
        }

        if matches!(self.input, Input::Reading) {
            let result = ready!(self.read.as_mut().expect("pending read").poll(cx));
            self.input = Input::Idle;
            let bytes = result?;
            if bytes.as_ref().is_empty() {
                self.input = Input::Eof;
                return Poll::Ready(Ok(()));
            }
            self.input = Input::Buffered {
                bytes: Prefix::Ring(bytes),
                offset: 0,
            };
        }

        if let Input::Buffered { bytes, offset } = &mut self.input {
            let available = &bytes.as_ref()[*offset..];
            let count = available.len().min(target.remaining());
            target.put_slice(&available[..count]);
            if count == available.len() {
                self.input = Input::Idle;
            } else {
                *offset += count;
            }
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for UringStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_write_vectored(cx, &[IoSlice::new(bytes)])
    }

    fn is_write_vectored(&self) -> bool {
        true
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        slices: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        ready!(self.as_mut().poll_flush(cx))?;
        let Some(chunk) = self.buffers.stage_write_vectored(slices, MAX_WRITE_BYTES) else {
            return Poll::Ready(Ok(0));
        };
        let count = chunk.as_ref().len();
        let socket = Rc::clone(&self.socket);
        let operation = async move { chunk.write_all(&socket).await };
        match &mut self.write {
            Some(write) => write.set(operation),
            None => self.write = Some(ReusableLocalBoxFuture::new(operation)),
        }
        self.writing = true;
        // Report the copied bytes as accepted and keep the submitted write until flush.
        if let Poll::Ready(result) = self.as_mut().poll_flush(cx) {
            result?;
        }
        Poll::Ready(Ok(count))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.writing {
            let result = ready!(self.write.as_mut().expect("pending write").poll(cx));
            self.writing = false;
            result?;
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.as_mut().poll_flush(cx))?;
        Poll::Ready(self.socket.shutdown(Shutdown::Write))
    }
}

impl Drop for UringStream {
    fn drop(&mut self) {
        if matches!(self.input, Input::Reading) || self.writing {
            let _ = self.socket.shutdown(Shutdown::Both);
        }
    }
}

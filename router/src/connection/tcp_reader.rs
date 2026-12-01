use super::buffer::{BUFFER_BYTES, Buffer, BufferPool};
use futures_io::AsyncRead;
use midwess_uring::{buf::BoundedBuf, net::TcpStream};
use reusable_box_future::ReusableLocalBoxFuture;
use std::{
    io, mem,
    net::Shutdown,
    pin::Pin,
    task::{Context, Poll, ready},
};

type ReadResult = (io::Result<usize>, ReadBuffer);

pub(super) struct TcpReader {
    state: ReadState,
    operation: Option<ReusableLocalBoxFuture<ReadResult>>,
}

enum ReadState {
    Ready(ReadBuffer),
    Reading,
}

struct ReadBuffer {
    socket: TcpStream,
    buffer: Buffer,
    offset: usize,
}

struct PendingRead(Option<ReadBuffer>);

impl Drop for PendingRead {
    fn drop(&mut self) {
        if let Some(read) = &self.0 {
            // A submitted read retains its descriptor until the ring completes it.
            let _ = read.socket.shutdown(Shutdown::Both);
        }
    }
}

impl TcpReader {
    pub(super) fn new(socket: TcpStream, buffers: &BufferPool) -> Self {
        Self {
            state: ReadState::Ready(ReadBuffer {
                socket,
                buffer: buffers.acquire(),
                offset: 0,
            }),
            operation: None,
        }
    }

    pub(super) fn into_inner(self) -> io::Result<TcpStream> {
        match self.state {
            ReadState::Ready(read) if read.buffer.bytes.is_empty() => Ok(read.socket),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "finish pending reads and consume buffered bytes before taking the socket",
            )),
        }
    }
}

impl AsyncRead for TcpReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if output.is_empty() {
            return Poll::Ready(Ok(0));
        }

        let reader = self.get_mut();
        if matches!(&reader.state, ReadState::Ready(read) if read.buffer.bytes.is_empty()) {
            let ReadState::Ready(read) = mem::replace(&mut reader.state, ReadState::Reading) else {
                unreachable!();
            };
            let operation = read_socket(read, output.len().min(BUFFER_BYTES));
            match &mut reader.operation {
                Some(slot) => slot.set(operation),
                None => reader.operation = Some(ReusableLocalBoxFuture::new(operation)),
            }
        }

        if matches!(reader.state, ReadState::Reading) {
            let operation = reader.operation.as_mut().expect("pending socket read");
            let (result, read) = ready!(operation.poll(cx));
            reader.state = ReadState::Ready(read);
            result?;
        }

        let ReadState::Ready(read) = &mut reader.state else {
            unreachable!();
        };
        let available = &read.buffer.bytes[read.offset..];
        let count = output.len().min(available.len());
        output[..count].copy_from_slice(&available[..count]);
        read.offset += count;
        if read.offset == read.buffer.bytes.len() {
            read.buffer.bytes.clear();
            read.offset = 0;
        }
        Poll::Ready(Ok(count))
    }
}

async fn read_socket(read: ReadBuffer, len: usize) -> ReadResult {
    let mut pending = PendingRead(Some(read));
    let read = pending.0.as_mut().expect("socket read buffer");
    let bytes = read.buffer.take_for_read(len);
    let (result, bytes) = read.socket.read(bytes.slice(..len)).await;
    read.buffer.bytes = bytes.into_inner();
    (result, pending.0.take().expect("completed socket read"))
}

use super::{RingBuffers, RingChunk, buffer::BUFFER_BYTES};
use futures_io::AsyncRead;
use reusable_box_future::ReusableLocalBoxFuture;
use std::{
    io, mem,
    net::Shutdown,
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio_uring::{BufResult, buf::BoundedBuf, net::TcpStream};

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
    buffers: RingBuffers,
    buffer: Option<RingChunk>,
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

struct PendingWrite<'a>(Option<&'a TcpStream>);

impl Drop for PendingWrite<'_> {
    fn drop(&mut self) {
        if let Some(socket) = self.0 {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

impl TcpReader {
    pub(super) fn new(socket: TcpStream, buffers: RingBuffers) -> Self {
        Self {
            state: ReadState::Ready(ReadBuffer {
                socket,
                buffers,
                buffer: None,
                offset: 0,
            }),
            operation: None,
        }
    }

    pub(super) fn into_inner(self) -> io::Result<TcpStream> {
        match self.state {
            ReadState::Ready(read) if read.buffer.is_none() => Ok(read.socket),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "finish pending reads and consume buffered bytes before taking the socket",
            )),
        }
    }

    pub(super) async fn write_all<B: BoundedBuf>(&self, buffer: B) -> BufResult<(), B> {
        let ReadState::Ready(read) = &self.state else {
            return (Err(io::ErrorKind::WouldBlock.into()), buffer);
        };
        let mut pending = PendingWrite(Some(&read.socket));
        let result = read.socket.write_all(buffer).await;
        pending.0 = None;
        result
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
        if matches!(&reader.state, ReadState::Ready(read) if read.buffer.is_none()) {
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
        let Some(buffer) = &read.buffer else {
            return Poll::Ready(Ok(0));
        };
        let available = &buffer.as_ref()[read.offset..];
        let count = output.len().min(available.len());
        output[..count].copy_from_slice(&available[..count]);
        read.offset += count;
        if read.offset == buffer.as_ref().len() {
            read.buffer = None;
            read.offset = 0;
        }
        Poll::Ready(Ok(count))
    }
}

async fn read_socket(read: ReadBuffer, len: usize) -> ReadResult {
    let mut pending = PendingRead(Some(read));
    let read = pending.0.as_mut().expect("socket read buffer");
    let result = read.buffers.read(&read.socket, len).await.map(|buffer| {
        let len = buffer.as_ref().len();
        read.buffer = Some(buffer);
        len
    });
    (result, pending.0.take().expect("completed socket read"))
}

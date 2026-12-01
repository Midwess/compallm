use crate::Pool;
use midwess_uring::{BufResult, buf::BoundedBuf, fs::File as RingFile};
use std::{fs::File, io};

/// A temporary file lease with its own logical length.
pub struct VirTemp {
    pool: Pool,
    state: Option<State>,
}

enum State {
    Ready(File),
    InUse {
        handle: File,
        file: RingFile,
        len: u64,
    },
}

impl VirTemp {
    pub(super) fn new(pool: Pool, file: File) -> Self {
        Self {
            pool,
            state: Some(State::Ready(file)),
        }
    }

    /// Returns the bytes written during the current lease.
    pub fn logical_len(&self) -> u64 {
        match self.state {
            Some(State::InUse { len, .. }) => len,
            _ => 0,
        }
    }

    /// Appends the buffer and returns it for reuse. Requires an active ring runtime.
    pub async fn write_all(&mut self, buffer: Vec<u8>) -> BufResult<(), Vec<u8>> {
        let offset = self.logical_len();
        let Some(end) = offset.checked_add(buffer.len() as u64) else {
            return (Err(io::ErrorKind::InvalidInput.into()), buffer);
        };
        let (handle, file) = match self.state.take() {
            Some(State::Ready(handle)) => match handle.try_clone() {
                Ok(file) => (handle, RingFile::from_std(file)),
                Err(error) => {
                    self.state = Some(State::Ready(handle));
                    return (Err(error), buffer);
                }
            },
            Some(State::InUse { handle, file, .. }) => (handle, file),
            None => return (Err(unavailable()), buffer),
        };
        let (result, buffer) = file.write_all_at(buffer, offset).await;
        if result.is_ok() {
            self.state = Some(State::InUse {
                handle,
                file,
                len: end,
            });
        }
        (result, buffer)
    }

    /// Reads into the buffer up to its capacity or the lease's logical end.
    /// Requires an active ring runtime.
    pub async fn read_at(&mut self, mut buffer: Vec<u8>, offset: u64) -> BufResult<usize, Vec<u8>> {
        let Some(state) = self.state.take() else {
            return (Err(unavailable()), buffer);
        };
        buffer.clear();
        if let State::InUse { file, len, .. } = &state {
            let count = len.saturating_sub(offset).min(buffer.capacity() as u64) as usize;
            if count > 0 {
                let (result, slice) = file.read_at(buffer.slice(..count), offset).await;
                self.state = Some(state);
                return (result, slice.into_inner());
            }
        }
        self.state = Some(state);
        (Ok(0), buffer)
    }
}

impl Drop for VirTemp {
    fn drop(&mut self) {
        let handle = match self.state.take() {
            Some(State::Ready(handle)) => handle,
            Some(State::InUse { handle, file, .. }) => {
                drop(file);
                handle
            }
            None => return,
        };
        self.pool.release(handle);
    }
}

fn unavailable() -> io::Error {
    io::Error::other("temporary file lease is unavailable")
}

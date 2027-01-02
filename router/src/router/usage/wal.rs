//! Usage records on local disk, kept until SlateDB has stored them.
//!
//! A file holds an 8-byte header and then records. A record is its length, the CRC-32 of the length
//! and payload, and the payload, which is an encoded `WriteRequest` with every row of one request.
use prost::Message;
use slatedb_grpc::proto::WriteRequest;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const HEADER: [u8; 8] = *b"CUSG\x01\0\0\0";
const RECORD_HEADER_BYTES: usize = 8;
const MAX_RECORD_BYTES: usize = 1024 * 1024;
/// Holds the largest record, so a read always makes progress. It stays below the 4 MiB limit of a
/// gRPC message.
const READ_BYTES: usize = MAX_RECORD_BYTES + RECORD_HEADER_BYTES;
const FILE_BYTES: u64 = 64 * 1024 * 1024;

struct Segment {
    path: PathBuf,
    length: u64,
    /// Everything before this offset is stored in SlateDB.
    stored: u64,
    /// Set when a row could not be read or stored. The file is then renamed instead of deleted.
    damaged: bool,
}

/// Records read from one file, and the offset after them.
pub(super) struct Batch {
    pub(super) request: WriteRequest,
    path: PathBuf,
    end: u64,
    damaged: bool,
}

pub(super) struct Wal {
    directory: PathBuf,
    max_bytes: u64,
    segments: VecDeque<Segment>,
    /// Appends go to the last segment. Files of an earlier process are only read.
    active: Option<File>,
    next_number: u64,
    unsynced_directory: bool,
    /// Holds the lock that keeps other processes out of the directory.
    _lock: File,
}

impl Wal {
    pub(super) fn open(directory: &Path, max_bytes: u64) -> io::Result<Self> {
        let context = |error: io::Error| {
            io::Error::new(
                error.kind(),
                format!("usage WAL directory {}: {error}", directory.display()),
            )
        };
        fs::create_dir_all(directory).map_err(context)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(".lock"))
            .map_err(context)?;
        lock.try_lock().map_err(|error| context(error.into()))?;

        let mut next_number = 1;
        let mut files = Vec::new();
        for entry in fs::read_dir(directory).map_err(context)? {
            let path = entry.map_err(context)?.path();
            let Some(number) = file_number(&path) else {
                continue;
            };
            next_number = next_number.max(number + 1);
            if path.extension().is_some_and(|extension| extension == "log") {
                files.push((number, path));
            }
        }
        files.sort_unstable();
        let segments = files
            .into_iter()
            .map(|(_, path)| {
                Ok(Segment {
                    length: fs::metadata(&path)?.len(),
                    path,
                    stored: 0,
                    damaged: false,
                })
            })
            .collect::<io::Result<_>>()
            .map_err(context)?;
        Ok(Self {
            directory: directory.to_owned(),
            max_bytes,
            segments,
            active: None,
            next_number,
            unsynced_directory: false,
            _lock: lock,
        })
    }

    pub(super) fn unstored_bytes(&self) -> u64 {
        self.segments
            .iter()
            .map(|segment| segment.length - segment.stored)
            .sum()
    }

    pub(super) fn append(&mut self, payload: &[u8]) -> io::Result<()> {
        if payload.len() > MAX_RECORD_BYTES {
            return Err(io::Error::other("usage record is too large"));
        }
        let length = (payload.len() as u32).to_le_bytes();
        let mut record = Vec::with_capacity(RECORD_HEADER_BYTES + payload.len());
        record.extend(length);
        record.extend(checksum(length, payload).to_le_bytes());
        record.extend(payload);
        let size = record.len() as u64;

        let disk_bytes: u64 = self.segments.iter().map(|segment| segment.length).sum();
        if disk_bytes + size > self.max_bytes {
            return Err(io::Error::other("usage WAL reached its disk limit"));
        }
        if self
            .segments
            .back()
            .is_none_or(|segment| segment.length + size > FILE_BYTES)
        {
            self.seal();
        }
        if self.active.is_none() {
            self.start_file()?;
        }
        let (Some(file), Some(segment)) = (&mut self.active, self.segments.back_mut()) else {
            return Err(io::Error::other("usage WAL has no open file"));
        };
        if let Err(error) = file.write_all(&record) {
            // Later records would be unreadable behind a partial one.
            if file.set_len(segment.length).is_err() {
                self.active = None;
            }
            return Err(error);
        }
        segment.length += size;
        Ok(())
    }

    fn start_file(&mut self) -> io::Result<()> {
        let path = self
            .directory
            .join(format!("usage-{:020}.log", self.next_number));
        let mut file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(&path)?;
        self.next_number += 1;
        self.unsynced_directory = true;
        file.write_all(&HEADER)?;
        self.segments.push_back(Segment {
            path,
            length: HEADER.len() as u64,
            stored: 0,
            damaged: false,
        });
        self.active = Some(file);
        Ok(())
    }

    /// Stops appending to the current file.
    fn seal(&mut self) {
        if let Err(error) = self.sync() {
            tracing::warn!(%error, "could not sync the usage WAL");
        }
        self.active = None;
    }

    pub(super) fn sync(&mut self) -> io::Result<()> {
        if let Some(file) = &self.active
            && let Err(error) = file.sync_data()
        {
            // The kernel can discard the failed pages, so a later sync of this file proves nothing.
            self.active = None;
            return Err(error);
        }
        // Windows cannot open a directory as a file.
        #[cfg(unix)]
        if self.unsynced_directory {
            File::open(&self.directory)?.sync_all()?;
        }
        self.unsynced_directory = false;
        Ok(())
    }

    /// Reads the oldest records that SlateDB has not stored.
    pub(super) fn next_batch(&mut self) -> io::Result<Option<Batch>> {
        loop {
            let Some(segment) = self.segments.front() else {
                return Ok(None);
            };
            if segment.stored == segment.length {
                if self.segments.len() == 1 && self.active.is_some() {
                    self.empty_active_file();
                    return Ok(None);
                }
                self.remove_front()?;
                continue;
            }
            let batch = read_batch(segment)?;
            if !batch.request.mutations.is_empty() {
                return Ok(Some(batch));
            }
            self.mark_stored(&batch, false);
        }
    }

    /// Marks the records of the batch as done. A rejected batch stays on disk for inspection.
    pub(super) fn mark_stored(&mut self, batch: &Batch, rejected: bool) {
        if let Some(segment) = self.segments.front_mut()
            && segment.path == batch.path
        {
            segment.stored = batch.end;
            segment.damaged |= batch.damaged || rejected;
        }
    }

    /// Reuses the file, so that an idle router leaves nothing to send again after a crash.
    fn empty_active_file(&mut self) {
        let empty = HEADER.len() as u64;
        if let (Some(file), Some(segment)) = (&self.active, self.segments.back_mut())
            && segment.length > empty
            && !segment.damaged
            && file.set_len(empty).is_ok()
        {
            segment.length = empty;
            segment.stored = empty;
        }
    }

    fn remove_front(&mut self) -> io::Result<()> {
        let Some(segment) = self.segments.front() else {
            return Ok(());
        };
        if segment.damaged {
            let kept = segment.path.with_extension("damaged");
            fs::rename(&segment.path, &kept)?;
            tracing::error!(path = %kept.display(), "kept a usage WAL file with unstored records");
        } else {
            match fs::remove_file(&segment.path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        self.segments.pop_front();
        Ok(())
    }

    /// Removes the files that SlateDB has stored in full.
    pub(super) fn finish(&mut self) {
        self.seal();
        if let Err(error) = self.next_batch() {
            tracing::warn!(%error, "could not clean up the usage WAL");
        }
    }
}

fn file_number(path: &Path) -> Option<u64> {
    path.file_stem()?
        .to_str()?
        .strip_prefix("usage-")?
        .parse()
        .ok()
}

fn checksum(length: [u8; 4], payload: &[u8]) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&length);
    hasher.update(payload);
    hasher.finalize()
}

/// Reads whole records from the first one that is not stored.
///
/// A record cut off by the end of the file is the one a crash interrupted, and is skipped. Any other
/// unreadable record ends the file, because the length of a damaged record cannot be trusted.
fn read_batch(segment: &Segment) -> io::Result<Batch> {
    let mut batch = Batch {
        request: WriteRequest::default(),
        path: segment.path.clone(),
        end: segment.stored,
        damaged: false,
    };
    let mut file = File::open(&segment.path)?;
    if segment.stored == 0 {
        let mut header = [0; HEADER.len()];
        if segment.length < header.len() as u64 {
            batch.end = segment.length;
            return Ok(batch);
        }
        file.read_exact(&mut header)?;
        if header != HEADER {
            batch.end = segment.length;
            batch.damaged = true;
            return Ok(batch);
        }
        batch.end = header.len() as u64;
    }
    file.seek(SeekFrom::Start(batch.end))?;
    let available = segment.length - batch.end;
    let mut bytes = Vec::new();
    file.take(available.min(READ_BYTES as u64))
        .read_to_end(&mut bytes)?;
    let reached_end = bytes.len() as u64 == available;

    let mut rest = bytes.as_slice();
    while !rest.is_empty() {
        let Some((header, body)) = rest.split_first_chunk::<RECORD_HEADER_BYTES>() else {
            if reached_end {
                batch.end = segment.length;
            }
            break;
        };
        let [l0, l1, l2, l3, c0, c1, c2, c3] = *header;
        let length = [l0, l1, l2, l3];
        let size = u32::from_le_bytes(length) as usize;
        if size > MAX_RECORD_BYTES {
            batch.end = segment.length;
            batch.damaged = true;
            break;
        }
        let Some((payload, next)) = body.split_at_checked(size) else {
            if reached_end {
                batch.end = segment.length;
            }
            break;
        };
        if checksum(length, payload) != u32::from_le_bytes([c0, c1, c2, c3])
            || batch.request.merge(payload).is_err()
        {
            batch.end = segment.length;
            batch.damaged = true;
            break;
        }
        batch.end += (RECORD_HEADER_BYTES + size) as u64;
        rest = next;
    }
    Ok(batch)
}

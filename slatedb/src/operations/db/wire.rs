use crate::proto;
use bytes::Bytes;
use slatedb::config::{DurabilityLevel, ReadOptions, ScanOptions, TracingOptions, WriteOptions};
use slatedb::{ErrorKind, FilterContext, IterationOrder, ValueDeletable};
use std::ops::Bound;
use tonic::Status;
use uuid::Uuid;

pub(super) fn required<T>(value: Option<T>, field: &str) -> Result<T, Status> {
    value.ok_or_else(|| Status::invalid_argument(format!("{field} is required")))
}

pub(super) fn key(value: Option<Bytes>) -> Result<Bytes, Status> {
    let key = required(value, "key")?;
    if key.is_empty() {
        return Err(Status::invalid_argument("key must not be empty"));
    }
    Ok(key)
}

pub(super) fn id(value: Option<Bytes>) -> Result<Uuid, Status> {
    Uuid::from_slice(&required(value, "id")?)
        .map_err(|_| Status::invalid_argument("id must contain 16 bytes"))
}

pub(crate) fn storage_error(error: slatedb::Error) -> Status {
    match error.kind() {
        ErrorKind::Transaction => Status::aborted("SlateDB transaction conflict"),
        ErrorKind::Closed(_) => Status::failed_precondition("SlateDB is closed"),
        ErrorKind::Unavailable => Status::unavailable("SlateDB storage is unavailable"),
        ErrorKind::Invalid => Status::invalid_argument("SlateDB rejected the operation"),
        ErrorKind::Data => Status::data_loss("SlateDB encountered invalid stored data"),
        _ => Status::internal("SlateDB operation failed"),
    }
}

fn durability(value: Option<i32>) -> Result<DurabilityLevel, Status> {
    match proto::DurabilityLevel::try_from(value.unwrap_or_default()) {
        Ok(proto::DurabilityLevel::Unspecified) => Ok(DurabilityLevel::default()),
        Ok(proto::DurabilityLevel::Memory) => Ok(DurabilityLevel::Memory),
        Ok(proto::DurabilityLevel::Remote) => Ok(DurabilityLevel::Remote),
        Err(_) => Err(Status::invalid_argument("invalid durability filter")),
    }
}

fn concurrency(value: Option<u32>, default: usize) -> Result<usize, Status> {
    match value {
        None => Ok(default),
        Some(value @ 1..=64) => Ok(value as usize),
        _ => Err(Status::invalid_argument(
            "concurrency must be between 1 and 64",
        )),
    }
}

impl TryFrom<proto::ReadOptions> for ReadOptions {
    type Error = Status;

    fn try_from(value: proto::ReadOptions) -> Result<Self, Status> {
        let defaults = Self::default();
        Ok(Self {
            durability_filter: durability(value.durability_filter)?,
            dirty: value.dirty.unwrap_or(defaults.dirty),
            cache_blocks: value.cache_blocks.unwrap_or(defaults.cache_blocks),
            max_concurrent_sources: concurrency(
                value.max_concurrent_sources,
                defaults.max_concurrent_sources,
            )?,
            filter_context: value.filter_context.map(FilterContext::Bytes),
            tracing_options: value.trace_id.map(TracingOptions::new),
        })
    }
}

impl TryFrom<proto::ScanOptions> for ScanOptions {
    type Error = Status;

    fn try_from(value: proto::ScanOptions) -> Result<Self, Status> {
        let defaults = Self::default();
        let order = match proto::ScanOrder::try_from(value.order.unwrap_or_default()) {
            Ok(proto::ScanOrder::Unspecified) => defaults.order,
            Ok(proto::ScanOrder::Ascending) => IterationOrder::Ascending,
            Ok(proto::ScanOrder::Descending) => IterationOrder::Descending,
            Err(_) => return Err(Status::invalid_argument("invalid scan order")),
        };
        let read_ahead_bytes = value
            .read_ahead_bytes
            .unwrap_or(defaults.read_ahead_bytes as u64);
        if read_ahead_bytes > 16 * 1024 * 1024 {
            return Err(Status::invalid_argument("read_ahead_bytes exceeds 16 MiB"));
        }
        Ok(Self {
            durability_filter: durability(value.durability_filter)?,
            dirty: value.dirty.unwrap_or(defaults.dirty),
            cache_blocks: value.cache_blocks.unwrap_or(defaults.cache_blocks),
            read_ahead_bytes: read_ahead_bytes as usize,
            max_fetch_tasks: concurrency(value.max_fetch_tasks, defaults.max_fetch_tasks)?,
            order,
            filter_context: value.filter_context.map(FilterContext::Bytes),
            tracing_options: value.trace_id.map(TracingOptions::new),
        })
    }
}

pub(super) fn range(
    range: Option<proto::KeyRange>,
    prefix: &[u8],
) -> Result<(Bound<Bytes>, Bound<Bytes>), Status> {
    let range = range.unwrap_or_default();
    let start = bound(range.start)?;
    let end = bound(range.end)?;
    let valid = match (&start, &end) {
        (Bound::Included(start), Bound::Included(end)) => start <= end,
        (
            Bound::Included(start) | Bound::Excluded(start),
            Bound::Included(end) | Bound::Excluded(end),
        ) => start < end,
        (Bound::Unbounded, Bound::Excluded(end)) => prefix.is_empty() || !end.is_empty(),
        _ => true,
    };
    if !valid {
        return Err(Status::invalid_argument(
            "scan bounds describe an empty or reversed range",
        ));
    }
    Ok((start, end))
}

fn bound(bound: Option<proto::KeyBound>) -> Result<Bound<Bytes>, Status> {
    let Some(bound) = bound else {
        return Ok(Bound::Unbounded);
    };
    let inclusive = bound.inclusive();
    let key = required(bound.key, "bound key")?;
    Ok(if inclusive {
        Bound::Included(key)
    } else {
        Bound::Excluded(key)
    })
}

impl TryFrom<proto::WriteOptions> for WriteOptions {
    type Error = Status;

    fn try_from(value: proto::WriteOptions) -> Result<Self, Status> {
        let seqnum = value.sequence_number();
        if seqnum > i64::MAX as u64 {
            return Err(Status::invalid_argument("sequence number exceeds i64::MAX"));
        }
        Ok(Self { seqnum })
    }
}

impl From<slatedb::WriteHandle> for proto::WriteReceipt {
    fn from(value: slatedb::WriteHandle) -> Self {
        Self {
            sequence_number: Some(value.seqnum()),
            created_at_unix_millis: Some(value.create_ts()),
        }
    }
}

impl From<slatedb::KeyValue> for proto::KeyValue {
    fn from(value: slatedb::KeyValue) -> Self {
        Self {
            key: Some(value.key),
            value: Some(value.value),
            sequence_number: Some(value.seq),
            created_at_unix_millis: Some(value.create_ts),
            expires_at_unix_millis: value.expire_ts,
        }
    }
}

impl From<slatedb::RowEntry> for proto::RowEntry {
    fn from(row: slatedb::RowEntry) -> Self {
        use proto::row_entry::Data;
        let data = match row.value {
            ValueDeletable::Value(value) => Data::Value(value),
            ValueDeletable::Merge(value) => Data::MergeOperand(value),
            ValueDeletable::Tombstone => Data::Tombstone(()),
        };
        Self {
            key: Some(row.key),
            data: Some(data),
            sequence_number: Some(row.seq),
            created_at_unix_millis: row.create_ts,
            expires_at_unix_millis: row.expire_ts,
        }
    }
}

use super::wire::{key, required};
use crate::proto::{self, mutation::Operation, ttl::Expiration};
use bytes::Bytes;
use slatedb::config::{MergeOptions, PutOptions, Ttl};
use tonic::Status;

pub(super) enum Mutation {
    Put(Bytes, Bytes, PutOptions),
    Delete(Bytes),
    Merge(Bytes, Bytes, MergeOptions),
}

impl TryFrom<proto::Mutation> for Mutation {
    type Error = Status;

    fn try_from(mutation: proto::Mutation) -> Result<Self, Status> {
        match required(mutation.operation, "operation")? {
            Operation::Put(put) => put.try_into(),
            Operation::Delete(delete) => delete.try_into(),
            Operation::Merge(merge) => merge.try_into(),
        }
    }
}

impl TryFrom<proto::PutMutation> for Mutation {
    type Error = Status;

    fn try_from(put: proto::PutMutation) -> Result<Self, Status> {
        let (key, value, options) = put_parts(put)?;
        Ok(Self::Put(key, value, options))
    }
}

impl TryFrom<proto::DeleteMutation> for Mutation {
    type Error = Status;

    fn try_from(delete: proto::DeleteMutation) -> Result<Self, Status> {
        Ok(Self::Delete(key(delete.key)?))
    }
}

impl TryFrom<proto::MergeMutation> for Mutation {
    type Error = Status;

    fn try_from(merge: proto::MergeMutation) -> Result<Self, Status> {
        let (key, operand, options) = merge_parts(merge)?;
        Ok(Self::Merge(key, operand, options))
    }
}

pub(super) fn put_parts(put: proto::PutMutation) -> Result<(Bytes, Bytes, PutOptions), Status> {
    Ok((
        key(put.key)?,
        required(put.value, "value")?,
        PutOptions { ttl: ttl(put.ttl)? },
    ))
}

pub(super) fn merge_parts(
    merge: proto::MergeMutation,
) -> Result<(Bytes, Bytes, MergeOptions), Status> {
    Ok((
        key(merge.key)?,
        required(merge.operand, "operand")?,
        MergeOptions {
            ttl: ttl(merge.ttl)?,
        },
    ))
}

fn ttl(ttl: Option<proto::Ttl>) -> Result<Ttl, Status> {
    Ok(match ttl.and_then(|ttl| ttl.expiration) {
        None => Ttl::Default,
        Some(Expiration::NoExpiry(())) => Ttl::NoExpiry,
        Some(Expiration::ExpireAfterMillis(millis)) if millis <= (i64::MAX / 2) as u64 => {
            Ttl::ExpireAfterMillis(millis)
        }
        Some(Expiration::ExpireAfterMillis(_)) => {
            return Err(Status::invalid_argument("relative TTL is too large"));
        }
        Some(Expiration::ExpireAtUnixMillis(millis)) => Ttl::ExpireAtMillis(millis),
    })
}

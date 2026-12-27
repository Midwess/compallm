use crate::proto;
use slatedb::config::{CloseOptions, FlushOptions, FlushType};
use tonic::Status;

pub(super) use crate::operations::db::wire::storage_error;

fn flush_type(value: i32) -> Result<Option<FlushType>, Status> {
    match proto::FlushType::try_from(value) {
        Ok(proto::FlushType::Unspecified) => Ok(None),
        Ok(proto::FlushType::Wal) => Ok(Some(FlushType::Wal)),
        Ok(proto::FlushType::Memtable) => Ok(Some(FlushType::MemTable)),
        Err(_) => Err(Status::invalid_argument("invalid flush type")),
    }
}

impl TryFrom<proto::FlushRequest> for FlushOptions {
    type Error = Status;

    fn try_from(request: proto::FlushRequest) -> Result<Self, Status> {
        Ok(Self {
            flush_type: flush_type(request.flush_type.unwrap_or_default())?
                .unwrap_or(Self::default().flush_type),
        })
    }
}

impl TryFrom<proto::CloseRequest> for CloseOptions {
    type Error = Status;

    fn try_from(request: proto::CloseRequest) -> Result<Self, Status> {
        use proto::close_request::FlushPolicy;
        let options = Self::default();
        Ok(match request.flush_policy {
            None => options,
            Some(FlushPolicy::SkipFlush(())) => options.with_flush_type(None),
            Some(FlushPolicy::FlushType(value)) => {
                let flush = flush_type(value)?.or_else(|| options.flush_type.clone());
                options.with_flush_type(flush)
            }
        })
    }
}

impl TryFrom<slatedb::VersionedManifest> for proto::Manifest {
    type Error = Status;

    fn try_from(manifest: slatedb::VersionedManifest) -> Result<Self, Status> {
        let json = serde_json::to_vec(&manifest)
            .map_err(|_| Status::internal("could not serialize the SlateDB manifest"))?;
        Ok(Self {
            id: Some(manifest.id()),
            json: Some(json.into()),
        })
    }
}

impl TryFrom<slatedb::DbStatus> for proto::DbStatus {
    type Error = Status;

    fn try_from(status: slatedb::DbStatus) -> Result<Self, Status> {
        let segment_prefixes = status
            .list_segments()
            .into_iter()
            .map(|segment| segment.prefix)
            .collect();
        let close_reason = status.close_reason.map(|reason| match reason {
            slatedb::CloseReason::Clean => proto::CloseReason::Clean,
            slatedb::CloseReason::Fenced => proto::CloseReason::Fenced,
            slatedb::CloseReason::Panic => proto::CloseReason::Panic,
            _ => proto::CloseReason::Unspecified,
        } as i32);
        Ok(Self {
            durable_sequence_number: Some(status.durable_seq),
            current_manifest: Some(status.current_manifest.try_into()?),
            segment_prefixes,
            close_reason,
        })
    }
}

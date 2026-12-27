use crate::proto::{self, slate_db_server::SlateDb};
use futures_util::stream::BoxStream;
use slatedb::{Db, DbStatus};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use tonic::{Request, Response, Status};

mod begin_transaction;
mod commit_transaction;
mod create_snapshot;
mod delete;
mod get;
mod get_key_value;
mod handles;
mod mark_transaction_read;
mod merge;
mod mutation;
mod put;
mod read;
mod release_snapshot;
mod rollback_transaction;
mod scan;
mod scan_prefix;
mod scan_prefix_by_recency;
mod unmark_transaction_write;
mod wait_for_durability;
pub(crate) mod wire;
mod write;
mod write_transaction;

#[derive(Clone)]
pub struct DbService {
    pub(super) db: Arc<Db>,
    pub(super) status: watch::Receiver<DbStatus>,
    handles: Arc<Mutex<handles::Handles>>,
}

impl DbService {
    pub fn new(db: Arc<Db>) -> Self {
        Self {
            status: db.subscribe(),
            db,
            handles: Arc::default(),
        }
    }

    pub(super) fn ensure_open(&self) -> Result<(), Status> {
        if self.status.borrow().close_reason.is_some() {
            return Err(Status::failed_precondition(
                "SlateDB is closed; restart the server to reopen it",
            ));
        }
        Ok(())
    }
}

#[tonic::async_trait]
impl SlateDb for DbService {
    async fn get(
        &self,
        request: Request<proto::GetRequest>,
    ) -> Result<Response<proto::GetResponse>, Status> {
        self.ensure_open()?;
        get::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn get_key_value(
        &self,
        request: Request<proto::GetRequest>,
    ) -> Result<Response<proto::GetKeyValueResponse>, Status> {
        self.ensure_open()?;
        get_key_value::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    type ScanStream = BoxStream<'static, Result<proto::KeyValue, Status>>;
    async fn scan(
        &self,
        request: Request<proto::ScanRequest>,
    ) -> Result<Response<Self::ScanStream>, Status> {
        self.ensure_open()?;
        scan::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    type ScanPrefixStream = BoxStream<'static, Result<proto::KeyValue, Status>>;
    async fn scan_prefix(
        &self,
        request: Request<proto::ScanPrefixRequest>,
    ) -> Result<Response<Self::ScanPrefixStream>, Status> {
        self.ensure_open()?;
        scan_prefix::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    type ScanPrefixByRecencyStream = BoxStream<'static, Result<proto::RowEntry, Status>>;
    async fn scan_prefix_by_recency(
        &self,
        request: Request<proto::ScanPrefixByRecencyRequest>,
    ) -> Result<Response<Self::ScanPrefixByRecencyStream>, Status> {
        self.ensure_open()?;
        scan_prefix_by_recency::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn put(
        &self,
        request: Request<proto::PutRequest>,
    ) -> Result<Response<proto::WriteReceipt>, Status> {
        self.ensure_open()?;
        put::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn delete(
        &self,
        request: Request<proto::DeleteRequest>,
    ) -> Result<Response<proto::WriteReceipt>, Status> {
        self.ensure_open()?;
        delete::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn merge(
        &self,
        request: Request<proto::MergeRequest>,
    ) -> Result<Response<proto::WriteReceipt>, Status> {
        self.ensure_open()?;
        merge::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn write(
        &self,
        request: Request<proto::WriteRequest>,
    ) -> Result<Response<proto::WriteReceipt>, Status> {
        self.ensure_open()?;
        write::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn wait_for_durability(
        &self,
        request: Request<proto::WaitForDurabilityRequest>,
    ) -> Result<Response<()>, Status> {
        self.ensure_open()?;
        wait_for_durability::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn begin_transaction(
        &self,
        request: Request<proto::BeginTransactionRequest>,
    ) -> Result<Response<proto::Transaction>, Status> {
        self.ensure_open()?;
        begin_transaction::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn write_transaction(
        &self,
        request: Request<proto::WriteTransactionRequest>,
    ) -> Result<Response<()>, Status> {
        self.ensure_open()?;
        write_transaction::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn mark_transaction_read(
        &self,
        request: Request<proto::TransactionKeysRequest>,
    ) -> Result<Response<()>, Status> {
        self.ensure_open()?;
        mark_transaction_read::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn unmark_transaction_write(
        &self,
        request: Request<proto::TransactionKeysRequest>,
    ) -> Result<Response<()>, Status> {
        self.ensure_open()?;
        unmark_transaction_write::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn commit_transaction(
        &self,
        request: Request<proto::CommitTransactionRequest>,
    ) -> Result<Response<proto::CommitTransactionResponse>, Status> {
        self.ensure_open()?;
        commit_transaction::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn rollback_transaction(
        &self,
        request: Request<proto::TransactionRef>,
    ) -> Result<Response<()>, Status> {
        self.ensure_open()?;
        rollback_transaction::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn create_snapshot(&self, _: Request<()>) -> Result<Response<proto::Snapshot>, Status> {
        self.ensure_open()?;
        create_snapshot::execute(self).map(Response::new)
    }

    async fn release_snapshot(
        &self,
        request: Request<proto::SnapshotRef>,
    ) -> Result<Response<()>, Status> {
        self.ensure_open()?;
        release_snapshot::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }
}

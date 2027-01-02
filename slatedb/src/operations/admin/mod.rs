use super::db::DbService;
use crate::proto::{self, slate_db_admin_server::SlateDbAdmin};
use futures_util::stream::BoxStream;
use slatedb::db_cache::DbCache;
use slatedb::{VersionedManifest, admin::Admin};
use std::sync::Arc;
use tokio::sync::Mutex;
use tonic::{Request, Response, Status};

mod begin_checkpoint;
mod checkpoint;
mod close;
mod create_checkpoint;
mod flush;
mod get_manifest;
mod get_status;
mod open;
mod refresh_manifest;
mod subscribe_status;
mod wait_for_checkpoint;
mod wire;

#[derive(Clone)]
pub struct AdminService {
    data: DbService,
    admin: Arc<Admin>,
    checkpoints: Arc<checkpoint::PendingCheckpoints>,
    close_result: Arc<Mutex<Option<Result<(), Status>>>>,
    pub(crate) cache: Option<Arc<dyn DbCache>>,
}

impl AdminService {
    pub fn new(data: DbService, admin: Admin) -> Self {
        Self {
            data,
            admin: Arc::new(admin),
            checkpoints: Arc::default(),
            close_result: Arc::default(),
            cache: None,
        }
    }

    async fn read_manifest(&self) -> Result<VersionedManifest, Status> {
        self.admin
            .read_manifest(None)
            .await
            .map_err(wire::storage_error)?
            .ok_or_else(|| Status::not_found("SlateDB manifest not found"))
    }
}

#[tonic::async_trait]
impl SlateDbAdmin for AdminService {
    async fn open(&self, _: Request<()>) -> Result<Response<()>, Status> {
        open::execute(self).map(Response::new)
    }

    async fn close(&self, request: Request<proto::CloseRequest>) -> Result<Response<()>, Status> {
        close::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn flush(&self, request: Request<proto::FlushRequest>) -> Result<Response<()>, Status> {
        flush::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn refresh_manifest(&self, _: Request<()>) -> Result<Response<()>, Status> {
        refresh_manifest::execute(self).await.map(Response::new)
    }

    async fn begin_checkpoint(
        &self,
        request: Request<proto::CreateCheckpointRequest>,
    ) -> Result<Response<proto::CheckpointRef>, Status> {
        begin_checkpoint::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn wait_for_checkpoint(
        &self,
        request: Request<proto::CheckpointRef>,
    ) -> Result<Response<proto::Checkpoint>, Status> {
        wait_for_checkpoint::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn create_checkpoint(
        &self,
        request: Request<proto::CreateCheckpointRequest>,
    ) -> Result<Response<proto::Checkpoint>, Status> {
        create_checkpoint::execute(self, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn get_manifest(&self, _: Request<()>) -> Result<Response<proto::Manifest>, Status> {
        get_manifest::execute(self).await.map(Response::new)
    }

    async fn get_status(&self, _: Request<()>) -> Result<Response<proto::DbStatus>, Status> {
        get_status::execute(self).map(Response::new)
    }

    type SubscribeStatusStream = BoxStream<'static, Result<proto::DbStatus, Status>>;
    async fn subscribe_status(
        &self,
        _: Request<()>,
    ) -> Result<Response<Self::SubscribeStatusStream>, Status> {
        Ok(Response::new(subscribe_status::execute(self)))
    }
}

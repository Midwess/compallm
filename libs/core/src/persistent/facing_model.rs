use async_trait::async_trait;

use super::ConnectionError;
use crate::facing_models::{
    FacingModel,
    router::{Route, Router},
};
use std::num::NonZeroU64;

#[derive(Debug, thiserror::Error)]
pub enum FacingModelRepositoryError {
    #[error("model not found")]
    NotFound,
    #[error("model name is already in use")]
    NameAlreadyExists,
    #[error("model revision changed")]
    RevisionConflict,
    #[error("database operation failed")]
    Database(#[from] anyhow::Error),
}

impl FacingModelRepositoryError {
    pub fn database(source: impl Into<anyhow::Error>) -> Self {
        Self::Database(source.into())
    }
}

impl From<ConnectionError> for FacingModelRepositoryError {
    fn from(error: ConnectionError) -> Self {
        Self::database(error)
    }
}

/// Uses the active `DbContext` and leaves transaction ownership to the caller.
#[async_trait]
pub trait FacingModelRepository: Send + Sync {
    /// Lists every model in the organization for management workflows.
    async fn find_all(
        &self,
        organization_id: u64,
        limit: u64,
    ) -> Result<Vec<FacingModel>, FacingModelRepositoryError>;

    async fn insert(
        &self,
        model: FacingModel,
        router: &Router,
    ) -> Result<FacingModel, FacingModelRepositoryError>;

    async fn update(&self, model: FacingModel) -> Result<FacingModel, FacingModelRepositoryError>;

    async fn replace_routes(
        &self,
        model: FacingModel,
        router_id: NonZeroU64,
        routes: &[Route],
    ) -> Result<FacingModel, FacingModelRepositoryError>;

    async fn delete(
        &self,
        organization_id: u64,
        facing_model_id: u64,
    ) -> Result<FacingModel, FacingModelRepositoryError>;
}

use async_trait::async_trait;

use super::ConnectionError;
use crate::integrated::{IntegratedModel, IntegratedProvider};

#[derive(Debug, thiserror::Error)]
pub enum IntegratedProviderRepositoryError {
    #[error("provider not found")]
    NotFound,
    #[error("provider name is already in use")]
    NameAlreadyExists,
    #[error("remove or replace routes using this integration first")]
    RoutesInUse,
    #[error("configuration changed; reload and retry")]
    Stale,
    #[error("database operation failed")]
    Database(#[from] anyhow::Error),
}

impl IntegratedProviderRepositoryError {
    pub fn database(source: impl Into<anyhow::Error>) -> Self {
        Self::Database(source.into())
    }
}

impl From<ConnectionError> for IntegratedProviderRepositoryError {
    fn from(error: ConnectionError) -> Self {
        Self::database(error)
    }
}

/// Uses the active `DbContext` and leaves transaction ownership to the caller.
#[async_trait]
pub trait IntegratedProviderRepository: Send + Sync {
    async fn find_all(
        &self,
        organization_id: u64,
        limit: u64,
    ) -> Result<Vec<IntegratedProvider>, IntegratedProviderRepositoryError>;

    /// Inserts the connection and its models atomically in one statement.
    /// All model ownership must match the parent entity.
    async fn insert(
        &self,
        provider: IntegratedProvider,
        models: &[IntegratedModel],
    ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError>;

    async fn update(
        &self,
        provider: IntegratedProvider,
    ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError>;

    async fn delete(
        &self,
        organization_id: u64,
        provider_id: u64,
    ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError>;
}

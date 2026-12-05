use std::num::NonZeroU64;

use async_trait::async_trait;

use super::facing_model::FacingModelRepositoryError;
use crate::facing_models::router::Router;

#[async_trait]
pub trait RouterRepository: Send + Sync {
    async fn find_by_id(
        &self,
        organization_id: u64,
        router_id: NonZeroU64,
    ) -> Result<Option<Router>, FacingModelRepositoryError>;
}

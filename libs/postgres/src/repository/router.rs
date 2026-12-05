use std::{collections::HashMap, num::NonZeroU64, sync::Arc};

use anyhow::Context;
use compallm_core::{
    facing_models::router::Router,
    persistent::{
        DbContext, facing_model::FacingModelRepositoryError,
        router::RouterRepository as CoreRouterRepository,
    },
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait};

use crate::{
    mappers::router::{StoredRoute, StoredRouter},
    postgres_connection::PostgresConnection,
    schema::{facing_models, integrated_models, integrated_providers, router_routes, routers},
};

use super::{
    facing_model::latest,
    integrated_provider::{hydrate, hydrate_models},
};

#[derive(Default)]
pub struct RouterRepository;

impl RouterRepository {
    pub async fn facing_models_using(
        &self,
        organization_id: u64,
        integrated_model_id: u64,
    ) -> Result<Vec<String>, FacingModelRepositoryError> {
        let organization = crate::to_bigint(organization_id).context("organization identity")?;
        let model = crate::to_bigint(integrated_model_id).context("integrated model identity")?;
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let routes = router_routes::Entity::find()
            .select_only()
            .column(router_routes::Column::RouterId)
            .filter(router_routes::Column::IntegratedModelId.eq(model))
            .into_query();
        let owners = routers::Entity::find()
            .select_only()
            .column(routers::Column::FacingModelRevisionId)
            .filter(routers::Column::OrganizationId.eq(organization))
            .filter(routers::Column::Id.in_subquery(routes))
            .into_query();
        latest(organization)
            .filter(facing_models::Column::Id.in_subquery(owners))
            .select_only()
            .column(facing_models::Column::Name)
            .order_by_asc(facing_models::Column::Name)
            .limit(10)
            .into_tuple()
            .all(connection)
            .await
            .map_err(FacingModelRepositoryError::database)
    }
}

#[async_trait::async_trait]
impl CoreRouterRepository for RouterRepository {
    async fn find_by_id(
        &self,
        organization_id: u64,
        router_id: NonZeroU64,
    ) -> Result<Option<Router>, FacingModelRepositoryError> {
        let organization = crate::to_bigint(organization_id).context("organization identity")?;
        let current = || {
            latest(organization)
                .select_only()
                .column(facing_models::Column::Id)
                .into_query()
        };
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let id = crate::to_bigint(router_id.get()).context("router identity")?;
        let live_router = || {
            routers::Entity::find_by_id(id)
                .filter(routers::Column::OrganizationId.eq(organization))
                .filter(routers::Column::FacingModelRevisionId.in_subquery(current()))
        };
        let Some(row) = live_router()
            .one(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?
        else {
            return Ok(None);
        };
        let routes = router_routes::Entity::find()
            .filter(router_routes::Column::RouterId.eq(row.id))
            .order_by_asc(router_routes::Column::Priority)
            .order_by_asc(router_routes::Column::Id)
            .all(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
        let memberships = integrated_models::Entity::find()
            .filter(
                integrated_models::Column::Id
                    .is_in(routes.iter().map(|route| route.integrated_model_id)),
            )
            .all(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
        let provider_rows = integrated_providers::Entity::find()
            .filter(integrated_providers::Column::OrganizationId.eq(organization))
            .filter(
                integrated_providers::Column::Id
                    .is_in(memberships.iter().map(|row| row.integrated_provider_id)),
            )
            .all(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
        let providers = hydrate(connection, provider_rows)
            .await
            .map_err(FacingModelRepositoryError::database)?
            .into_iter()
            .map(|provider| (provider.id(), Arc::new(provider)))
            .collect::<HashMap<_, _>>();
        let models = hydrate_models(connection, memberships, |id| {
            u64::try_from(id)
                .ok()
                .and_then(|id| providers.get(&id))
                .map(Arc::as_ref)
        })
        .await
        .map_err(FacingModelRepositoryError::database)?
        .into_iter()
        .map(|model| (model.id(), Arc::new(model)))
        .collect::<HashMap<_, _>>();
        if live_router()
            .one(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?
            .is_none()
        {
            return Ok(None);
        }
        let routes = routes
            .into_iter()
            .map(|route| {
                let model_id = crate::from_bigint(route.integrated_model_id)
                    .context("integrated model identity")?;
                let model = models
                    .get(&model_id)
                    .context("missing routed integration membership")?;
                let provider = providers
                    .get(&model.provider_id())
                    .context("missing routed provider")?;
                StoredRoute(route, Arc::clone(provider), Arc::clone(model)).try_into()
            })
            .collect::<Result<Vec<_>, FacingModelRepositoryError>>()?;
        Ok(Some(Router::try_from(StoredRouter(row, routes))?))
    }
}

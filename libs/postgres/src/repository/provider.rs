use std::collections::HashMap;

use anyhow::Context;
use compallm_core::{
    persistent::{
        DbContext,
        provider::{ProviderRepository as CoreProviderRepository, ProviderRepositoryError},
    },
    provider::Provider,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DbErr, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    RuntimeErr, Set, prelude::BigDecimal,
};

use crate::{
    catalog::{entities::provider as catalog, repository::load_models, write::install_model},
    mappers::provider::{InstalledModel, InstalledProvider, ProviderSnapshot},
    postgres_connection::PostgresConnection,
    schema::{integrated_provider_models as memberships, integrated_providers as installations},
};

#[derive(Default)]
pub struct ProviderRepository;

fn database_id(id: u64) -> Result<i64, ProviderRepositoryError> {
    if id == 0 {
        return Err(anyhow::anyhow!("identity must be positive").into());
    }
    Ok(crate::to_bigint(id).context("installation identity exceeds BIGINT")?)
}

fn write_error(error: DbErr) -> ProviderRepositoryError {
    if let DbErr::Exec(RuntimeErr::SqlxError(driver)) | DbErr::Query(RuntimeErr::SqlxError(driver)) =
        &error
        && let sea_orm::sqlx::Error::Database(database) = driver.as_ref()
        && database.is_unique_violation()
        && database
            .constraint()
            .is_some_and(|name| name.starts_with("integrated_providers_organization"))
    {
        return ProviderRepositoryError::NameAlreadyExists;
    }
    ProviderRepositoryError::database(error)
}

async fn hydrate(
    connection: &PostgresConnection,
    rows: Vec<installations::Model>,
    with_models: bool,
) -> Result<Vec<Provider>, ProviderRepositoryError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let configs = catalog::Entity::find()
        .filter(catalog::Column::Id.is_in(rows.iter().map(|row| row.provider_catalog_id.clone())))
        .all(connection)
        .await
        .map_err(write_error)?;
    let configs = configs
        .into_iter()
        .map(|row| (row.id.0.clone(), row))
        .collect::<HashMap<_, _>>();

    let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
    let mut providers = rows
        .into_iter()
        .map(|row| {
            let config = configs
                .get(&row.provider_catalog_id)
                .context("missing installed provider configuration")?;
            Provider::try_from(InstalledProvider(row, config.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;

    if with_models {
        let rows = memberships::Entity::find()
            .filter(memberships::Column::IntegratedProviderId.is_in(ids.iter().copied()))
            .order_by_asc(memberships::Column::Id)
            .all(connection)
            .await
            .map_err(write_error)?;
        let model_ids = rows
            .iter()
            .map(|row| row.model_catalog_id.clone())
            .collect::<Vec<_>>();
        let models = load_models(connection, &model_ids)
            .await
            .map_err(write_error)?;
        let positions = ids
            .into_iter()
            .enumerate()
            .map(|(index, id)| (id, index))
            .collect::<HashMap<_, _>>();
        for membership in rows {
            let model = models
                .get(&membership.model_catalog_id)
                .context("missing installed model configuration")?;
            let provider = &mut providers[positions[&membership.integrated_provider_id]];
            let selected = InstalledModel(&membership, provider, model).try_into()?;
            provider.models.push(selected);
        }
    }
    Ok(providers)
}

#[async_trait::async_trait]
impl CoreProviderRepository for ProviderRepository {
    async fn find_all(
        &self,
        organization_id: u64,
        limit: u64,
    ) -> Result<Vec<Provider>, ProviderRepositoryError> {
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let rows = installations::Entity::find()
            .filter(installations::Column::OrganizationId.eq(database_id(organization_id)?))
            .order_by_asc(installations::Column::Id)
            .limit(limit)
            .all(connection)
            .await
            .map_err(write_error)?;
        hydrate(connection, rows, false).await
    }

    async fn insert(&self, mut provider: Provider) -> Result<Provider, ProviderRepositoryError> {
        let organization = database_id(provider.organization_id())?;
        let id = database_id(provider.id())?;
        if provider.models.iter().any(|model| {
            model.id() == 0
                || model.organization_id() != provider.organization_id()
                || model.provider_id() != provider.id()
        }) {
            return Err(anyhow::anyhow!("invalid installed model identity or ownership").into());
        }

        provider.models.retain(|model| model.enabled);
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            let origin = provider.catalog_origin_id().map(BigDecimal::from);
            let catalog_id = BigDecimal::from(provider.id());
            let snapshot = ProviderSnapshot {
                id: catalog_id.clone(),
                resource_id: catalog_id.clone(),
                revision: BigDecimal::from(1),
                origin,
                namespace: format!("org-{organization}"),
                resource_key: format!("provider-{id}"),
            };
            catalog::ActiveModel::try_from((snapshot, &provider))?
                .insert(connection)
                .await
                .map_err(write_error)?;
            installations::ActiveModel {
                id: Set(id),
                organization_id: Set(organization),
                name: Set(provider.name.clone()),
                provider_catalog_id: Set(catalog_id.clone()),
                credentials: Set(Some(String::from(provider.api_key.clone()))),
            }
            .insert(connection)
            .await
            .map_err(write_error)?;

            let mut model_rows = Vec::with_capacity(provider.models.len());
            for model in &provider.models {
                let base = model
                    .template
                    .as_ref()
                    .and_then(|template| template.revision_id)
                    .map(BigDecimal::from);
                let config =
                    install_model(connection, model, catalog_id.clone(), organization, base)
                        .await
                        .map_err(write_error)?;
                model_rows.push(memberships::ActiveModel {
                    id: Set(database_id(model.id())?),
                    integrated_provider_id: Set(id),
                    model_catalog_id: Set(config),
                });
            }
            if !model_rows.is_empty() {
                memberships::Entity::insert_many(model_rows)
                    .exec_without_returning(connection)
                    .await
                    .map_err(write_error)?;
            }
            Ok(provider)
        })
    }

    async fn update(&self, mut provider: Provider) -> Result<Provider, ProviderRepositoryError> {
        let organization = database_id(provider.organization_id())?;
        let id = database_id(provider.id())?;
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            let row = installations::Entity::find_by_id(id)
                .filter(installations::Column::OrganizationId.eq(organization))
                .lock_exclusive()
                .one(connection)
                .await
                .map_err(write_error)?
                .ok_or(ProviderRepositoryError::NotFound)?;
            let config = catalog::Entity::find_by_id(crate::catalog::entities::CatalogId(
                row.provider_catalog_id.clone(),
            ))
            .one(connection)
            .await
            .map_err(write_error)?
            .context("missing installed provider configuration")?;
            let current = Provider::try_from(InstalledProvider(row.clone(), config.clone()))?;
            if current.connection.base_url != provider.connection.base_url
                && current.config_url == provider.config_url
            {
                provider.config_url = None;
            }

            let mut update: installations::ActiveModel = row.into();
            if (
                current.connection,
                current.headers,
                current.description,
                current.logo_url,
                current.config_url,
            ) != (
                provider.connection.clone(),
                provider.headers.clone(),
                provider.description.clone(),
                provider.logo_url.clone(),
                provider.config_url.clone(),
            ) {
                let next_id = BigDecimal::from(
                    crate::next_id()
                        .await
                        .context("provider revision identity")?,
                );
                let snapshot = ProviderSnapshot {
                    id: next_id.clone(),
                    resource_id: config.resource_id,
                    revision: config.revision + BigDecimal::from(1),
                    origin: config.based_on_id,
                    namespace: config.namespace,
                    resource_key: config.resource_key,
                };
                catalog::ActiveModel::try_from((snapshot, &provider))?
                    .insert(connection)
                    .await
                    .map_err(write_error)?;
                update.provider_catalog_id = Set(next_id);
            }
            update.name = Set(provider.name.clone());
            update.credentials = Set(Some(String::from(provider.api_key.clone())));
            let row = update.update(connection).await.map_err(write_error)?;
            hydrate(connection, vec![row], true)
                .await?
                .pop()
                .ok_or(ProviderRepositoryError::NotFound)
        })
    }

    async fn delete(
        &self,
        organization_id: u64,
        provider_id: u64,
    ) -> Result<Provider, ProviderRepositoryError> {
        let organization = database_id(organization_id)?;
        let id = database_id(provider_id)?;
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            let rows = installations::Entity::delete_many()
                .filter(installations::Column::Id.eq(id))
                .filter(installations::Column::OrganizationId.eq(organization))
                .exec_with_returning(connection)
                .await
                .map_err(write_error)?;
            hydrate(connection, rows, false)
                .await?
                .pop()
                .ok_or(ProviderRepositoryError::NotFound)
        })
    }
}

impl ProviderRepository {
    pub async fn find_by_id(&self, id: u64) -> Result<Option<Provider>, ProviderRepositoryError> {
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let row = installations::Entity::find_by_id(database_id(id)?)
            .one(connection)
            .await
            .map_err(write_error)?;
        Ok(hydrate(connection, row.into_iter().collect(), true)
            .await?
            .pop())
    }

    pub async fn list(
        &self,
        pagination: compallm_query::Pagination,
        scope: &str,
    ) -> Result<compallm_query::Connection<Provider>, crate::query::QueryCompileError> {
        use crate::query::IntoSeaQuery;

        let context = DbContext::current().map_err(|error| DbErr::Custom(error.to_string()))?;
        let connection = PostgresConnection::from_context(&context)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let page = Box::new(compallm_query::Query::default())
            .plan_page(
                installations::Entity::find(),
                pagination,
                vec![compallm_query::OrderBy {
                    field: "id".into(),
                    direction: compallm_query::OrderByDirection::AscNullsLast,
                }],
                100,
                scope,
            )?
            .fetch(connection)
            .await?;
        let (cursors, rows): (Vec<_>, Vec<_>) = page
            .edges
            .into_iter()
            .map(|edge| (edge.cursor, edge.node))
            .unzip();
        let nodes = hydrate(connection, rows, true)
            .await
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        Ok(compallm_query::Connection {
            edges: cursors
                .into_iter()
                .zip(nodes)
                .map(|(cursor, node)| compallm_query::Edge { cursor, node })
                .collect(),
            page_info: page.page_info,
        })
    }
}

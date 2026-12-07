use std::collections::HashMap;

use anyhow::Context;
use compallm_core::{
    integrated::{IntegratedModel, IntegratedProvider},
    persistent::{
        DbContext,
        integrated_provider::{
            IntegratedProviderRepository as CoreIntegratedProviderRepository,
            IntegratedProviderRepositoryError,
        },
    },
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, QueryTrait, RuntimeErr, Set, sea_query::Expr,
};

use crate::{
    catalog::{
        assembly::provider_rules,
        entities::{model as catalog_model, provider as catalog, rule},
        repository::load_models,
        write::install_model,
    },
    mappers::integrated_provider::{InstalledModel, InstalledProvider, ProviderSnapshot},
    postgres_connection::PostgresConnection,
    schema::{integrated_models as memberships, integrated_providers as installations},
};

#[derive(Default)]
pub struct IntegratedProviderRepository;

fn database_id(id: u64) -> Result<i64, IntegratedProviderRepositoryError> {
    if id == 0 {
        return Err(anyhow::anyhow!("identity must be positive").into());
    }
    Ok(crate::to_bigint(id).context("installation identity exceeds BIGINT")?)
}

fn write_error(error: DbErr) -> IntegratedProviderRepositoryError {
    if let DbErr::Exec(RuntimeErr::SqlxError(driver)) | DbErr::Query(RuntimeErr::SqlxError(driver)) =
        &error
        && let sea_orm::sqlx::Error::Database(database) = driver.as_ref()
    {
        if database.is_unique_violation()
            && database
                .constraint()
                .is_some_and(|name| name.starts_with("integrated_providers_organization"))
        {
            return IntegratedProviderRepositoryError::NameAlreadyExists;
        }
        if (database.is_foreign_key_violation() || database.code().as_deref() == Some("23001"))
            && database.constraint() == Some("router_routes_integrated_model_fk")
        {
            return IntegratedProviderRepositoryError::RoutesInUse;
        }
    }
    IntegratedProviderRepositoryError::database(error)
}

pub(crate) async fn hydrate(
    connection: &PostgresConnection,
    rows: Vec<installations::Model>,
) -> Result<Vec<IntegratedProvider>, IntegratedProviderRepositoryError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let configs = catalog::Entity::find()
        .filter(catalog::Column::Id.is_in(rows.iter().map(|row| row.provider_catalog_id)))
        .all(connection)
        .await
        .map_err(write_error)?;
    let configs = configs
        .into_iter()
        .map(|row| (row.id, row))
        .collect::<HashMap<_, _>>();

    let rules = provider_rules(connection, configs.keys().cloned())
        .await
        .map_err(write_error)?;
    rows.into_iter()
        .map(|row| {
            let config = configs
                .get(&row.provider_catalog_id)
                .context("missing installed provider configuration")?;
            let mut provider =
                IntegratedProvider::try_from(InstalledProvider(row, config.clone()))?;
            if let Some(rules) = rules.get(&config.id) {
                provider.catalog_mut().rules = rules
                    .iter()
                    .cloned()
                    .map(TryInto::try_into)
                    .collect::<Result<_, _>>()
                    .map_err(write_error)?;
            }
            Ok(provider)
        })
        .collect()
}

async fn copy_provider_rules(
    connection: &PostgresConnection,
    source: i64,
    destination: i64,
) -> Result<(), IntegratedProviderRepositoryError> {
    let rules = rule::Entity::find()
        .filter(rule::Column::CatalogProviderId.eq(source))
        .all(connection)
        .await
        .map_err(write_error)?;
    if !rules.is_empty() {
        rule::Entity::insert_many(rules.into_iter().map(|row| {
            let mut row: rule::ActiveModel = row.into();
            row.id = sea_orm::NotSet;
            row.catalog_provider_id = Set(Some(destination));
            row
        }))
        .exec_without_returning(connection)
        .await
        .map_err(write_error)?;
    }
    Ok(())
}

pub(crate) async fn hydrate_models<'a>(
    connection: &PostgresConnection,
    rows: Vec<memberships::Model>,
    mut provider: impl FnMut(i64) -> Option<&'a IntegratedProvider>,
) -> Result<Vec<IntegratedModel>, IntegratedProviderRepositoryError> {
    let model_ids = rows
        .iter()
        .map(|row| row.model_catalog_id)
        .collect::<Vec<_>>();
    let definitions = load_models(connection, &model_ids)
        .await
        .map_err(write_error)?;
    rows.iter()
        .map(|row| {
            let catalog = definitions
                .get(&row.model_catalog_id)
                .context("missing installed model configuration")?;
            let provider =
                provider(row.integrated_provider_id).context("missing installed model provider")?;
            InstalledModel(row, provider, catalog.clone()).try_into()
        })
        .collect()
}

#[async_trait::async_trait]
impl CoreIntegratedProviderRepository for IntegratedProviderRepository {
    async fn find_all(
        &self,
        organization_id: u64,
        limit: u64,
    ) -> Result<Vec<IntegratedProvider>, IntegratedProviderRepositoryError> {
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let rows = installations::Entity::find()
            .filter(installations::Column::OrganizationId.eq(database_id(organization_id)?))
            .order_by_asc(installations::Column::Id)
            .limit(limit)
            .all(connection)
            .await
            .map_err(write_error)?;
        hydrate(connection, rows).await
    }

    async fn insert(
        &self,
        provider: IntegratedProvider,
        models: &[IntegratedModel],
    ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError> {
        let organization = database_id(provider.organization_id())?;
        let id = database_id(provider.id())?;
        if models.iter().any(|model| {
            model.id() == 0
                || model.organization_id() != provider.organization_id()
                || model.provider_id() != provider.id()
        }) {
            return Err(anyhow::anyhow!("invalid installed model identity or ownership").into());
        }

        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            let origin = provider.catalog_origin_id().map(database_id).transpose()?;
            let catalog_id = id;
            let snapshot = ProviderSnapshot {
                id: catalog_id,
                resource_id: catalog_id,
                revision: i64::from(1),
                origin,
                namespace: format!("org-{organization}"),
                resource_key: format!("provider-{id}"),
            };
            let parent = catalog::ActiveModel::try_from((snapshot, &provider))?
                .insert(connection)
                .await
                .map_err(write_error)?;
            if let Some(origin) = origin {
                copy_provider_rules(connection, origin, catalog_id).await?;
            }
            let row = installations::ActiveModel {
                id: Set(id),
                organization_id: Set(organization),
                name: Set(provider.name.clone()),
                provider_catalog_id: Set(catalog_id),
                credentials: Set(provider.credential().cloned().map(String::from)),
            }
            .insert(connection)
            .await
            .map_err(write_error)?;

            let mut model_rows = Vec::with_capacity(models.len());
            for model in models {
                let base = model.catalog().revision_id.map(database_id).transpose()?;
                let config = install_model(
                    connection,
                    model.catalog(),
                    &parent,
                    organization,
                    base,
                    false,
                )
                .await
                .map_err(write_error)?;
                model_rows.push(memberships::ActiveModel {
                    id: Set(database_id(model.id())?),
                    integrated_provider_id: Set(id),
                    model_catalog_id: Set(config),
                    enabled: Set(true),
                });
            }
            if !model_rows.is_empty() {
                memberships::Entity::insert_many(model_rows)
                    .exec_without_returning(connection)
                    .await
                    .map_err(write_error)?;
            }
            hydrate(connection, vec![row])
                .await?
                .pop()
                .ok_or(IntegratedProviderRepositoryError::NotFound)
        })
    }

    async fn update(
        &self,
        provider: IntegratedProvider,
    ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError> {
        self.update_with(provider.organization_id(), provider.id(), |_| Ok(provider))
            .await
    }

    async fn delete(
        &self,
        organization_id: u64,
        provider_id: u64,
    ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError> {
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
            hydrate(connection, rows)
                .await?
                .pop()
                .ok_or(IntegratedProviderRepositoryError::NotFound)
        })
    }
}

impl IntegratedProviderRepository {
    pub async fn add_model(
        &self,
        provider: &IntegratedProvider,
        model: IntegratedModel,
    ) -> Result<IntegratedModel, IntegratedProviderRepositoryError> {
        let id = database_id(provider.id())?;
        let organization = database_id(provider.organization_id())?;
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let conn = PostgresConnection::from_context(&context)?;
            conn.query_one(
                &sea_orm::sea_query::Query::select()
                    .expr(
                        sea_orm::sea_query::Func::cust(sea_orm::sea_query::Alias::new(
                            "pg_advisory_xact_lock",
                        ))
                        .arg(id),
                    )
                    .to_owned(),
            )
            .await
            .map_err(write_error)?;
            let parent = installations::Entity::find_by_id(id)
                .one(conn)
                .await
                .map_err(write_error)?
                .ok_or(IntegratedProviderRepositoryError::NotFound)?;
            let keys = memberships::Entity::find()
                .select_only()
                .column(memberships::Column::ModelCatalogId)
                .filter(memberships::Column::IntegratedProviderId.eq(id))
                .into_query();
            let duplicate = catalog_model::Entity::find()
                .filter(catalog_model::Column::Id.in_subquery(keys))
                .filter(
                    sea_orm::Condition::any()
                        .add(catalog_model::Column::ResourceKey.eq(&model.catalog().id))
                        .add(catalog_model::Column::UpstreamModelId.eq(&model.catalog().name)),
                )
                .one(conn)
                .await
                .map_err(write_error)?
                .is_some();
            if duplicate {
                return Err(IntegratedProviderRepositoryError::Stale);
            }
            let snapshot = catalog::Entity::find_by_id(parent.provider_catalog_id)
                .one(conn)
                .await
                .map_err(write_error)?
                .ok_or(IntegratedProviderRepositoryError::NotFound)?;
            let configuration = install_model(
                conn,
                model.catalog(),
                &snapshot,
                organization,
                model.catalog().revision_id.map(database_id).transpose()?,
                true,
            )
            .await
            .map_err(write_error)?;
            memberships::ActiveModel {
                id: Set(database_id(model.id())?),
                integrated_provider_id: Set(id),
                model_catalog_id: Set(configuration),
                enabled: Set(true),
            }
            .insert(conn)
            .await
            .map_err(write_error)?;
            Ok(model)
        })
    }

    pub async fn set_model_enabled(
        &self,
        provider_id: u64,
        model_id: u64,
        enabled: bool,
    ) -> Result<bool, IntegratedProviderRepositoryError> {
        let context = DbContext::current()?;
        let conn = PostgresConnection::from_context(&context)?;
        let changed = memberships::Entity::update_many()
            .col_expr(memberships::Column::Enabled, Expr::val(enabled))
            .filter(memberships::Column::Id.eq(database_id(model_id)?))
            .filter(memberships::Column::IntegratedProviderId.eq(database_id(provider_id)?))
            .exec(conn)
            .await
            .map_err(write_error)?;
        Ok(changed.rows_affected == 1)
    }
    pub async fn update_model(
        &self,
        model: IntegratedModel,
        changed: &[String],
    ) -> Result<IntegratedModel, IntegratedProviderRepositoryError> {
        let id = database_id(model.id())?;
        let provider_id = database_id(model.provider_id())?;
        let revision = database_id(
            model
                .catalog()
                .revision_id
                .context("missing installed model revision")?,
        )?;
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let conn = PostgresConnection::from_context(&context)?;
            let current = memberships::Entity::find_by_id(id)
                .filter(memberships::Column::IntegratedProviderId.eq(provider_id))
                .lock_exclusive()
                .one(conn)
                .await
                .map_err(write_error)?
                .ok_or(IntegratedProviderRepositoryError::NotFound)?;
            if current.model_catalog_id != revision {
                return Err(IntegratedProviderRepositoryError::Stale);
            }
            let next = crate::catalog::write::revise_installed_model(
                conn,
                revision,
                model.catalog(),
                changed,
            )
            .await
            .map_err(write_error)?;
            let result = memberships::Entity::update_many()
                .col_expr(memberships::Column::ModelCatalogId, Expr::val(next))
                .filter(memberships::Column::Id.eq(id))
                .exec(conn)
                .await
                .map_err(write_error)?;
            if result.rows_affected != 1 {
                return Err(IntegratedProviderRepositoryError::NotFound);
            }
            let mut model = model;
            model.catalog_mut().revision_id =
                Some(crate::from_bigint(next).context("model revision identity")?);
            Ok(model)
        })
    }

    pub async fn update_with(
        &self,
        organization_id: u64,
        provider_id: u64,
        change: impl FnOnce(
            IntegratedProvider,
        ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError>,
    ) -> Result<IntegratedProvider, IntegratedProviderRepositoryError> {
        let organization = database_id(organization_id)?;
        let id = database_id(provider_id)?;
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
                .ok_or(IntegratedProviderRepositoryError::NotFound)?;
            let config = catalog::Entity::find_by_id(row.provider_catalog_id)
                .one(connection)
                .await
                .map_err(write_error)?
                .context("missing installed provider configuration")?;
            let current =
                IntegratedProvider::try_from(InstalledProvider(row.clone(), config.clone()))?;
            let mut provider = change(current.clone())?;
            if current.catalog().connection.base_url != provider.catalog().connection.base_url
                && current.catalog().config_url == provider.catalog().config_url
            {
                provider.catalog_mut().config_url = None;
            }

            let mut update: installations::ActiveModel = row.into();
            if (
                &current.catalog().connection,
                &current.catalog().connection_protocol,
                &current.catalog().connection_parameters,
                &current.catalog().headers,
                &current.catalog().description,
                &current.catalog().logo_url,
                &current.catalog().config_url,
            ) != (
                &provider.catalog().connection,
                &provider.catalog().connection_protocol,
                &provider.catalog().connection_parameters,
                &provider.catalog().headers,
                &provider.catalog().description,
                &provider.catalog().logo_url,
                &provider.catalog().config_url,
            ) {
                let next_id = database_id(
                    crate::next_id()
                        .await
                        .context("provider revision identity")?,
                )?;
                let snapshot = ProviderSnapshot {
                    id: next_id,
                    resource_id: config.resource_id,
                    revision: config.revision + 1,
                    origin: config.based_on_id,
                    namespace: config.namespace,
                    resource_key: config.resource_key,
                };
                catalog::ActiveModel::try_from((snapshot, &provider))?
                    .insert(connection)
                    .await
                    .map_err(write_error)?;
                copy_provider_rules(connection, config.id, next_id).await?;
                update.provider_catalog_id = Set(next_id);
            }
            update.name = Set(provider.name.clone());
            update.credentials = Set(provider.credential().cloned().map(String::from));
            let row = update.update(connection).await.map_err(write_error)?;
            hydrate(connection, vec![row])
                .await?
                .pop()
                .ok_or(IntegratedProviderRepositoryError::NotFound)
        })
    }

    pub async fn find_by_id(
        &self,
        id: u64,
    ) -> Result<Option<IntegratedProvider>, IntegratedProviderRepositoryError> {
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let row = installations::Entity::find_by_id(database_id(id)?)
            .one(connection)
            .await
            .map_err(write_error)?;
        Ok(hydrate(connection, row.into_iter().collect()).await?.pop())
    }

    pub async fn models(
        &self,
        provider: &IntegratedProvider,
    ) -> Result<Vec<IntegratedModel>, IntegratedProviderRepositoryError> {
        let provider_id = database_id(provider.id())?;
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let rows = memberships::Entity::find()
            .filter(memberships::Column::IntegratedProviderId.eq(provider_id))
            .order_by_asc(memberships::Column::Id)
            .all(connection)
            .await
            .map_err(write_error)?;
        hydrate_models(connection, rows, |id| {
            (id == provider_id).then_some(provider)
        })
        .await
    }

    pub async fn remove_model(
        &self,
        provider_id: u64,
        model_id: u64,
    ) -> Result<bool, IntegratedProviderRepositoryError> {
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let result = memberships::Entity::delete_many()
            .filter(memberships::Column::IntegratedProviderId.eq(database_id(provider_id)?))
            .filter(memberships::Column::Id.eq(database_id(model_id)?))
            .exec(connection)
            .await
            .map_err(write_error)?;
        Ok(result.rows_affected != 0)
    }

    pub async fn model(
        &self,
        provider: &IntegratedProvider,
        model_id: u64,
    ) -> Result<Option<IntegratedModel>, IntegratedProviderRepositoryError> {
        let provider_id = database_id(provider.id())?;
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let row = memberships::Entity::find_by_id(database_id(model_id)?)
            .filter(memberships::Column::IntegratedProviderId.eq(provider_id))
            .one(connection)
            .await
            .map_err(write_error)?;
        Ok(hydrate_models(connection, row.into_iter().collect(), |id| {
            (id == provider_id).then_some(provider)
        })
        .await?
        .pop())
    }

    pub async fn list(
        &self,
        pagination: compallm_query::Pagination,
        scope: &str,
    ) -> Result<compallm_query::Connection<IntegratedProvider>, crate::query::QueryCompileError>
    {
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
        let nodes = hydrate(connection, rows)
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

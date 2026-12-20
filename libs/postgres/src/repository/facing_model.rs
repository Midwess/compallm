use std::{collections::HashMap, num::NonZeroU64};

use anyhow::Context;
use compallm_core::{
    facing_models::{
        FacingModel,
        router::{Route, Router},
    },
    persistent::{
        DbContext,
        facing_model::{
            FacingModelRepository as CoreFacingModelRepository, FacingModelRepositoryError,
        },
    },
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Select,
    sea_query::{Alias, Expr, Func, Query},
};

use crate::{
    catalog::entities::rule,
    mappers::facing_model::StoredFacingModel,
    postgres_connection::PostgresConnection,
    schema::{facing_models, router_routes, routers},
};

#[derive(Default)]
pub struct FacingModelRepository;

impl FacingModelRepository {
    pub async fn find_by_id(
        &self,
        organization_id: u64,
        facing_model_id: u64,
    ) -> Result<Option<FacingModel>, FacingModelRepositoryError> {
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let Some(row) = organization_models(database_id(organization_id)?)
            .filter(facing_models::Column::ResourceId.eq(database_id(facing_model_id)?))
            .one(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?
        else {
            return Ok(None);
        };
        with_rules(connection, row).await.map(Some)
    }
}

fn database_id(value: u64) -> Result<i64, FacingModelRepositoryError> {
    Ok(crate::to_bigint(value).context("model identity exceeds BIGINT")?)
}

pub(super) fn organization_models(organization_id: i64) -> Select<facing_models::Entity> {
    facing_models::Entity::find().filter(facing_models::Column::OrganizationId.eq(organization_id))
}

async fn check_name(
    connection: &PostgresConnection,
    model: &FacingModel,
) -> Result<(), FacingModelRepositoryError> {
    let namespace = database_id(model.organization_id())?;
    let resource = model.id().context("missing model identity")?;
    // One writer at a time per organization checks the current set of model names.
    connection
        .query_one(
            &Query::select()
                .expr(Func::cust(Alias::new("pg_advisory_xact_lock")).arg(namespace))
                .to_owned(),
        )
        .await
        .map_err(FacingModelRepositoryError::database)?;
    if organization_models(namespace)
        .filter(facing_models::Column::Name.eq(&model.configuration().name))
        .filter(facing_models::Column::ResourceId.ne(database_id(resource.get())?))
        .one(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?
        .is_some()
    {
        return Err(FacingModelRepositoryError::NameAlreadyExists);
    }
    Ok(())
}

async fn load_rules(
    connection: &PostgresConnection,
    rows: &[facing_models::Model],
) -> Result<HashMap<i64, Vec<rule::Model>>, FacingModelRepositoryError> {
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    let mut grouped = HashMap::<_, Vec<_>>::new();
    for row in rule::Entity::find()
        .filter(rule::Column::FacingModelRevisionId.is_in(rows.iter().map(|row| row.id)))
        .order_by_desc(rule::Column::Priority)
        .order_by_asc(rule::Column::Name)
        .all(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?
    {
        let owner = row
            .facing_model_revision_id
            .context("missing facing model rule owner")?;
        grouped.entry(owner).or_default().push(row);
    }
    Ok(grouped)
}

async fn insert_routes<'a>(
    connection: &PostgresConnection,
    organization: i64,
    router_id: i64,
    routes: impl ExactSizeIterator<Item = &'a Route>,
) -> Result<(), FacingModelRepositoryError> {
    if routes.len() == 0 {
        return Ok(());
    }
    let mut rows = Vec::with_capacity(routes.len());
    for route in routes {
        if database_id(route.model().organization_id())? != organization {
            return Err(anyhow::anyhow!("route is outside the facing model organization").into());
        }
        rows.push(router_routes::ActiveModel::try_from((
            route,
            router_id,
            fresh_id().await?,
        ))?);
    }
    router_routes::Entity::insert_many(rows)
        .exec_without_returning(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?;
    Ok(())
}

async fn fresh_id() -> Result<i64, FacingModelRepositoryError> {
    database_id(
        crate::next_id()
            .await
            .context("facing model routing identity")?,
    )
}

async fn with_rules(
    connection: &PostgresConnection,
    row: facing_models::Model,
) -> Result<FacingModel, FacingModelRepositoryError> {
    let mut rules = load_rules(connection, std::slice::from_ref(&row)).await?;
    let nested = rules.remove(&row.id).unwrap_or_default();
    FacingModel::try_from(StoredFacingModel(row, nested))
}

#[async_trait::async_trait]
impl CoreFacingModelRepository for FacingModelRepository {
    async fn find_all(
        &self,
        organization_id: u64,
        limit: u64,
    ) -> Result<Vec<FacingModel>, FacingModelRepositoryError> {
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let rows = organization_models(database_id(organization_id)?)
            .order_by_asc(facing_models::Column::ResourceId)
            .limit(limit)
            .all(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
        let mut rules = load_rules(connection, &rows).await?;
        rows.into_iter()
            .map(|row| {
                let nested = rules.remove(&row.id).unwrap_or_default();
                FacingModel::try_from(StoredFacingModel(row, nested))
            })
            .collect()
    }

    async fn insert(
        &self,
        model: FacingModel,
        router: &Router,
    ) -> Result<FacingModel, FacingModelRepositoryError> {
        if model.router_id() != Some(router.id())
            || model.organization_id() != router.organization_id()
        {
            return Err(
                anyhow::anyhow!("default router does not belong to the facing model").into(),
            );
        }
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            check_name(connection, &model).await?;
            let saved = facing_models::ActiveModel::try_from(&model)?
                .insert(connection)
                .await
                .map_err(FacingModelRepositoryError::database)?;
            routers::ActiveModel::try_from((router, saved.id))?
                .insert(connection)
                .await
                .map_err(FacingModelRepositoryError::database)?;
            insert_routes(
                connection,
                saved.organization_id,
                saved.router_id,
                router.routes().iter(),
            )
            .await?;
            FacingModel::try_from(StoredFacingModel(saved, Vec::new()))
        })
    }

    async fn update(&self, model: FacingModel) -> Result<FacingModel, FacingModelRepositoryError> {
        let organization = database_id(model.organization_id())?;
        let id = database_id(model.id().context("missing facing model identity")?.get())?;
        let values = facing_models::ActiveModel::try_from(model.configuration())?;
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            check_name(connection, &model).await?;
            let saved = facing_models::Entity::update_many()
                .filter(facing_models::Column::OrganizationId.eq(organization))
                .filter(facing_models::Column::ResourceId.eq(id))
                .set(values)
                .exec_with_returning(connection)
                .await
                .map_err(FacingModelRepositoryError::database)?
                .pop()
                .ok_or(FacingModelRepositoryError::NotFound)?;
            with_rules(connection, saved).await
        })
    }

    async fn remove_route(
        &self,
        organization_id: u64,
        facing_model_id: u64,
        router_id: NonZeroU64,
        route_id: NonZeroU64,
    ) -> Result<FacingModel, FacingModelRepositoryError> {
        let organization = database_id(organization_id)?;
        let model = database_id(facing_model_id)?;
        let router = database_id(router_id.get())?;
        let route = database_id(route_id.get())?;
        let context = DbContext::current()?;
        let connection = PostgresConnection::from_context(&context)?;
        let current = organization_models(organization)
            .filter(facing_models::Column::ResourceId.eq(model))
            .one(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?
            .ok_or(FacingModelRepositoryError::NotFound)?;
        let current = with_rules(connection, current).await?;
        if current.router_id() != Some(router_id)
            && !current
                .rules()
                .iter()
                .any(|rule| rule.router_id == Some(router_id))
        {
            return Err(FacingModelRepositoryError::NotFound);
        }
        let deleted = router_routes::Entity::delete_many()
            .filter(router_routes::Column::Id.eq(route))
            .filter(router_routes::Column::RouterId.eq(router))
            .exec(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
        if deleted.rows_affected != 1 {
            return Err(FacingModelRepositoryError::NotFound);
        }
        Ok(current)
    }

    async fn delete(
        &self,
        organization_id: u64,
        facing_model_id: u64,
    ) -> Result<FacingModel, FacingModelRepositoryError> {
        let organization = database_id(organization_id)?;
        let model = database_id(facing_model_id)?;
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            let current = organization_models(organization)
                .filter(facing_models::Column::ResourceId.eq(model))
                .lock_exclusive()
                .one(connection)
                .await
                .map_err(FacingModelRepositoryError::database)?
                .ok_or(FacingModelRepositoryError::NotFound)?;
            let row = if current.enabled {
                facing_models::Entity::update_many()
                    .filter(facing_models::Column::Id.eq(current.id))
                    .col_expr(facing_models::Column::Enabled, Expr::val(false))
                    .exec_with_returning(connection)
                    .await
                    .map_err(FacingModelRepositoryError::database)?
                    .pop()
                    .ok_or(FacingModelRepositoryError::NotFound)?
            } else {
                current
            };
            with_rules(connection, row).await
        })
    }
}

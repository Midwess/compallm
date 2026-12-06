use std::{collections::HashMap, num::NonZeroU64};

use anyhow::Context;
use compallm_core::{
    facing_models::{
        FacingModel, FacingModelRevision,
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
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, ExprTrait, QueryFilter,
    QueryOrder, QuerySelect, Select, Set,
    prelude::BigDecimal,
    sea_query::{Alias, Expr, Func, Query},
};

use crate::{
    catalog::entities::{default_source, rule},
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
        let Some(row) = latest(database_id(organization_id)?)
            .filter(facing_models::Column::ResourceId.eq(BigDecimal::from(facing_model_id)))
            .one(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?
        else {
            return Ok(None);
        };
        let mut rules = load_rules(connection, std::slice::from_ref(&row)).await?;
        let nested = rules.remove(&row.id).unwrap_or_default();
        FacingModel::try_from(StoredFacingModel(row, nested)).map(Some)
    }
}

fn database_id(value: u64) -> Result<i64, FacingModelRepositoryError> {
    Ok(crate::to_bigint(value).context("model identity exceeds BIGINT")?)
}

pub(super) fn latest(organization_id: i64) -> Select<facing_models::Entity> {
    let current = Alias::new("facing_models");
    let newer = Alias::new("newer");
    let revisions = Query::select()
        .expr(Expr::val(1))
        .from_as(facing_models::Entity, newer.clone())
        .and_where(
            Expr::col((newer.clone(), facing_models::Column::OrganizationId)).eq(organization_id),
        )
        .and_where(
            Expr::col((newer.clone(), facing_models::Column::ResourceId)).eq(Expr::col((
                current.clone(),
                facing_models::Column::ResourceId,
            ))),
        )
        .and_where(
            Expr::col((newer, facing_models::Column::Revision))
                .gt(Expr::col((current, facing_models::Column::Revision))),
        )
        .to_owned();
    facing_models::Entity::find()
        .filter(facing_models::Column::OrganizationId.eq(organization_id))
        .filter(Expr::exists(revisions).not())
}

async fn check_name(
    connection: &PostgresConnection,
    model: &FacingModel,
) -> Result<(), FacingModelRepositoryError> {
    let namespace = database_id(model.organization_id())?;
    let resource = model
        .revision()
        .context("missing model revision")?
        .resource_id;
    // One writer at a time per organization checks the current set of model names.
    connection
        .query_one(
            &Query::select()
                .expr(Func::cust(Alias::new("pg_advisory_xact_lock")).arg(namespace))
                .to_owned(),
        )
        .await
        .map_err(FacingModelRepositoryError::database)?;
    if latest(namespace)
        .filter(facing_models::Column::Name.eq(&model.configuration().name))
        .filter(facing_models::Column::ResourceId.ne(BigDecimal::from(resource.get())))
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

async fn copy_sources(
    connection: &PostgresConnection,
    previous: i64,
    next: i64,
) -> Result<(), FacingModelRepositoryError> {
    for row in default_source::Entity::find()
        .filter(default_source::Column::FacingModelRevisionId.eq(previous))
        .all(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?
    {
        let mut carried: default_source::ActiveModel = row.into();
        carried.id = Set(BigDecimal::from(
            crate::next_id().await.context("default source identity")?,
        )
        .into());
        carried.facing_model_revision_id = Set(Some(next));
        carried
            .insert(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
    }
    Ok(())
}

async fn save_router(
    connection: &PostgresConnection,
    router: routers::ActiveModel,
    previous: Option<i64>,
    replacement: Option<&[Route]>,
) -> Result<(), FacingModelRepositoryError> {
    let router = router
        .insert(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?;

    let rows = if let Some(routes) = replacement {
        let mut rows = Vec::with_capacity(routes.len());
        for route in routes {
            if database_id(route.model().organization_id())? != router.organization_id {
                return Err(
                    anyhow::anyhow!("route is outside the facing model organization").into(),
                );
            }
            rows.push(router_routes::ActiveModel::try_from((
                route,
                router.id,
                fresh_id().await?,
            ))?);
        }
        rows
    } else if let Some(previous) = previous {
        let rows = router_routes::Entity::find()
            .filter(router_routes::Column::RouterId.eq(previous))
            .order_by_asc(router_routes::Column::Id)
            .all(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
        let mut copied = Vec::with_capacity(rows.len());
        for row in rows {
            let mut row: router_routes::ActiveModel = row.into();
            row.id = Set(fresh_id().await?);
            row.router_id = Set(router.id);
            copied.push(row);
        }
        copied
    } else {
        Vec::new()
    };
    if !rows.is_empty() {
        router_routes::Entity::insert_many(rows)
            .exec_without_returning(connection)
            .await
            .map_err(FacingModelRepositoryError::database)?;
    }
    Ok(())
}

async fn copy_router(
    connection: &PostgresConnection,
    model: &facing_models::Model,
    id: i64,
    previous: i64,
    replacement: Option<&[Route]>,
) -> Result<(), FacingModelRepositoryError> {
    let old = routers::Entity::find_by_id(previous)
        .filter(routers::Column::OrganizationId.eq(model.organization_id))
        .one(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?
        .context("missing router for previous revision")?;
    let mut router: routers::ActiveModel = old.into();
    router.id = Set(id);
    router.facing_model_revision_id = Set(model.id);
    save_router(connection, router, Some(previous), replacement).await
}

async fn fresh_id() -> Result<i64, FacingModelRepositoryError> {
    database_id(
        crate::next_id()
            .await
            .context("facing model routing identity")?,
    )
}

async fn publish(
    connection: &PostgresConnection,
    model: FacingModel,
    replacement: Option<(i64, &[Route])>,
) -> Result<FacingModel, FacingModelRepositoryError> {
    let revision = model.revision().context("missing facing model revision")?;
    check_name(connection, &model).await?;
    let current = latest(database_id(model.organization_id())?)
        .filter(facing_models::Column::ResourceId.eq(BigDecimal::from(revision.resource_id.get())))
        .one(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?
        .ok_or(FacingModelRepositoryError::NotFound)?;
    if current.id != database_id(revision.row_id.get())? {
        return Err(FacingModelRepositoryError::RevisionConflict);
    }
    let mut rules = load_rules(connection, std::slice::from_ref(&current)).await?;
    let rules = rules.remove(&current.id).unwrap_or_default();
    if let Some((router_id, _)) = replacement
        && router_id != current.router_id
        && !rules.iter().any(|rule| rule.router_id == Some(router_id))
    {
        return Err(FacingModelRepositoryError::NotFound);
    }

    let next = FacingModelRevision {
        resource_id: revision.resource_id,
        row_id: NonZeroU64::new(
            crate::next_id()
                .await
                .context("facing model revision identity")?,
        )
        .context("zero facing model revision identity")?,
        revision: revision
            .revision
            .checked_add(1)
            .context("facing model revision overflow")?,
    };
    let value =
        FacingModel::from_revision(model.organization_id(), next, model.configuration().clone())
            .with_routing(next.row_id, Vec::new());
    let saved = facing_models::ActiveModel::try_from(&value)?
        .insert(connection)
        .await
        .map_err(FacingModelRepositoryError::database)?;
    copy_router(
        connection,
        &saved,
        saved.router_id,
        current.router_id,
        replacement
            .filter(|(id, _)| *id == current.router_id)
            .map(|(_, routes)| routes),
    )
    .await?;
    let mut saved_rules = Vec::with_capacity(rules.len());
    for rule in rules {
        let previous_router = rule.router_id;
        let mut carried: rule::ActiveModel = rule.into();
        carried.id = Set(BigDecimal::from(crate::next_id().await.context("rule identity")?).into());
        carried.facing_model_revision_id = Set(Some(saved.id));
        let router_id = if previous_router.is_some() {
            Some(fresh_id().await?)
        } else {
            None
        };
        carried.router_id = Set(router_id);
        saved_rules.push(
            carried
                .insert(connection)
                .await
                .map_err(FacingModelRepositoryError::database)?,
        );
        if let (Some(id), Some(previous)) = (router_id, previous_router) {
            copy_router(
                connection,
                &saved,
                id,
                previous,
                replacement
                    .filter(|(id, _)| Some(*id) == previous_router)
                    .map(|(_, routes)| routes),
            )
            .await?;
        }
    }
    copy_sources(connection, current.id, saved.id).await?;
    FacingModel::try_from(StoredFacingModel(saved, saved_rules))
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
        let rows = latest(database_id(organization_id)?)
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
        let revision = model.revision().context("missing facing model identity")?;
        if revision.revision != NonZeroU64::MIN {
            return Err(anyhow::anyhow!("new facing model must start at revision 1").into());
        }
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
            save_router(
                connection,
                routers::ActiveModel::try_from((router, saved.id))?,
                None,
                Some(router.routes()),
            )
            .await?;
            FacingModel::try_from(StoredFacingModel(saved, Vec::new()))
        })
    }

    async fn update(&self, model: FacingModel) -> Result<FacingModel, FacingModelRepositoryError> {
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            publish(connection, model, None).await
        })
    }

    async fn replace_routes(
        &self,
        model: FacingModel,
        router_id: NonZeroU64,
        routes: &[Route],
    ) -> Result<FacingModel, FacingModelRepositoryError> {
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            publish(
                connection,
                model,
                Some((database_id(router_id.get())?, routes)),
            )
            .await
        })
    }

    async fn delete(
        &self,
        organization_id: u64,
        facing_model_id: u64,
    ) -> Result<FacingModel, FacingModelRepositoryError> {
        let db = DbContext::current()?;
        compallm_core::transaction!(db, {
            let context = DbContext::current()?;
            let connection = PostgresConnection::from_context(&context)?;
            let current = latest(database_id(organization_id)?)
                .filter(facing_models::Column::ResourceId.eq(BigDecimal::from(facing_model_id)))
                .one(connection)
                .await
                .map_err(FacingModelRepositoryError::database)?
                .ok_or(FacingModelRepositoryError::NotFound)?;
            let mut rules = load_rules(connection, std::slice::from_ref(&current)).await?;
            let nested = rules.remove(&current.id).unwrap_or_default();
            let current = FacingModel::try_from(StoredFacingModel(current, nested))?;
            if !current.configuration().enabled {
                return Ok(current);
            }
            let mut config = current.configuration().clone();
            config.enabled = false;
            let revised = FacingModel::from_revision(
                organization_id,
                current.revision().context("facing model revision")?,
                config,
            );
            publish(connection, revised, None).await
        })
    }
}

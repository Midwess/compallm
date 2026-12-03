use std::{collections::HashMap, num::NonZeroU64};

use anyhow::Context;
use compallm_core::{
    model::{Model, ModelRevision},
    persistent::{
        DbContext,
        model::{ModelRepository as CoreModelRepository, ModelRepositoryError},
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
    mappers::model::StoredModel,
    postgres_connection::PostgresConnection,
    schema::{model_router as routes, models},
};

#[derive(Default)]
pub struct ModelRepository;

fn database_id(value: u64) -> Result<i64, ModelRepositoryError> {
    Ok(crate::to_bigint(value).context("model identity exceeds BIGINT")?)
}

fn latest(organization_id: i64) -> Select<models::Entity> {
    let current = Alias::new("models");
    let newer = Alias::new("newer");
    let revisions = Query::select()
        .expr(Expr::val(1))
        .from_as(models::Entity, newer.clone())
        .and_where(Expr::col((newer.clone(), models::Column::OrganizationId)).eq(organization_id))
        .and_where(
            Expr::col((newer.clone(), models::Column::ResourceId))
                .eq(Expr::col((current.clone(), models::Column::ResourceId))),
        )
        .and_where(
            Expr::col((newer, models::Column::Revision))
                .gt(Expr::col((current, models::Column::Revision))),
        )
        .to_owned();
    models::Entity::find()
        .filter(models::Column::OrganizationId.eq(organization_id))
        .filter(Expr::exists(revisions).not())
}

async fn check_name(
    connection: &PostgresConnection,
    model: &Model,
) -> Result<(), ModelRepositoryError> {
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
        .map_err(ModelRepositoryError::database)?;
    if latest(namespace)
        .filter(models::Column::Name.eq(&model.configuration().name))
        .filter(models::Column::ResourceId.ne(BigDecimal::from(resource.get())))
        .one(connection)
        .await
        .map_err(ModelRepositoryError::database)?
        .is_some()
    {
        return Err(ModelRepositoryError::NameAlreadyExists);
    }
    Ok(())
}

async fn carry_rules(
    connection: &PostgresConnection,
    previous: i64,
    next: i64,
    existing: Vec<routes::Model>,
) -> Result<Vec<routes::ActiveModel>, ModelRepositoryError> {
    let rules = rule::Entity::find()
        .filter(rule::Column::ModelId.eq(previous))
        .all(connection)
        .await
        .map_err(ModelRepositoryError::database)?;
    let mut ids = HashMap::with_capacity(rules.len());
    for row in rules {
        let id = BigDecimal::from(crate::next_id().await.context("rule identity")?);
        ids.insert(row.id.0.clone(), id.clone());
        let mut carried: rule::ActiveModel = row.into();
        carried.id = Set(id.into());
        carried.model_id = Set(Some(next));
        carried
            .insert(connection)
            .await
            .map_err(ModelRepositoryError::database)?;
    }

    let sources = default_source::Entity::find()
        .filter(default_source::Column::ModelId.eq(previous))
        .all(connection)
        .await
        .map_err(ModelRepositoryError::database)?;
    for row in sources {
        let mut carried: default_source::ActiveModel = row.into();
        carried.id = Set(BigDecimal::from(
            crate::next_id().await.context("default source identity")?,
        )
        .into());
        carried.model_id = Set(Some(next));
        carried
            .insert(connection)
            .await
            .map_err(ModelRepositoryError::database)?;
    }

    let mut targets = Vec::new();
    for row in existing {
        let Some(rule_id) = row.rule_id.as_ref() else {
            continue;
        };
        let id = ids
            .get(rule_id)
            .context("missing rule on conditional target")?
            .clone();
        let mut carried: routes::ActiveModel = row.into();
        carried.id = Set(database_id(
            crate::next_id().await.context("route identity")?,
        )?);
        carried.rule_id = Set(Some(id));
        carried.model_id = Set(next);
        targets.push(carried);
    }
    Ok(targets)
}

async fn store(
    connection: &PostgresConnection,
    value: Model,
    previous: Option<i64>,
) -> Result<Model, ModelRepositoryError> {
    let model = models::ActiveModel::try_from(&value)?;
    let saved = model
        .insert(connection)
        .await
        .map_err(ModelRepositoryError::database)?;
    let mut rows = match previous {
        Some(id) => {
            let existing = routes::Entity::find()
                .filter(routes::Column::OrganizationId.eq(saved.organization_id))
                .filter(routes::Column::ModelId.eq(id))
                .filter(routes::Column::RuleId.is_not_null())
                .all(connection)
                .await
                .map_err(ModelRepositoryError::database)?;
            carry_rules(connection, id, saved.id, existing).await?
        }
        None => Vec::new(),
    };
    for target in &value.configuration().targets {
        let route = database_id(crate::next_id().await.context("route identity")?)?;
        rows.push(routes::ActiveModel::try_from((
            route,
            saved.organization_id,
            saved.id,
            target,
        ))?);
    }
    if !rows.is_empty() {
        routes::Entity::insert_many(rows)
            .exec_without_returning(connection)
            .await
            .map_err(ModelRepositoryError::database)?;
    }
    Ok(value)
}

#[async_trait::async_trait]
impl CoreModelRepository for ModelRepository {
    async fn find_all(
        &self,
        organization_id: u64,
        limit: u64,
    ) -> Result<Vec<Model>, ModelRepositoryError> {
        let organization_id = database_id(organization_id)?;
        let current = DbContext::current()?;
        let connection = PostgresConnection::from_context(&current)?;
        let rows = latest(organization_id)
            .order_by_asc(models::Column::ResourceId)
            .limit(limit)
            .all(connection)
            .await
            .map_err(ModelRepositoryError::database)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let routes = routes::Entity::find()
            .filter(routes::Column::OrganizationId.eq(organization_id))
            .filter(routes::Column::ModelId.is_in(rows.iter().map(|m| m.id)))
            .filter(routes::Column::RuleId.is_null())
            .order_by_asc(routes::Column::Priority)
            .order_by_asc(routes::Column::Id)
            .all(connection)
            .await
            .map_err(ModelRepositoryError::database)?;
        let mut grouped = HashMap::<_, Vec<_>>::new();
        for row in routes {
            grouped.entry(row.model_id).or_default().push(row);
        }
        rows.into_iter()
            .map(|row| {
                let targets = grouped.remove(&row.id).unwrap_or_default();
                Model::try_from(StoredModel(row, targets))
            })
            .collect()
    }

    async fn insert(&self, model: Model) -> Result<Model, ModelRepositoryError> {
        let context = DbContext::current()?;
        let revision = model.revision().context("missing model identity")?;
        if revision.revision != NonZeroU64::MIN {
            return Err(anyhow::anyhow!("new model must start at revision 1").into());
        }
        compallm_core::transaction!(context, {
            let current = DbContext::current()?;
            let connection = PostgresConnection::from_context(&current)?;
            check_name(connection, &model).await?;
            store(connection, model, None).await
        })
    }

    async fn update(&self, model: Model) -> Result<Model, ModelRepositoryError> {
        let context = DbContext::current()?;
        compallm_core::transaction!(context, {
            let current = DbContext::current()?;
            let connection = PostgresConnection::from_context(&current)?;
            publish(connection, model).await
        })
    }

    async fn delete(
        &self,
        organization_id: u64,
        model_id: u64,
    ) -> Result<Model, ModelRepositoryError> {
        let context = DbContext::current()?;
        compallm_core::transaction!(context, {
            let current = DbContext::current()?;
            let connection = PostgresConnection::from_context(&current)?;
            let organization = database_id(organization_id)?;
            let previous = latest(organization)
                .filter(models::Column::ResourceId.eq(BigDecimal::from(model_id)))
                .one(connection)
                .await
                .map_err(ModelRepositoryError::database)?
                .ok_or(ModelRepositoryError::NotFound)?;
            let routes = routes::Entity::find()
                .filter(routes::Column::OrganizationId.eq(organization))
                .filter(routes::Column::ModelId.eq(previous.id))
                .filter(routes::Column::RuleId.is_null())
                .all(connection)
                .await
                .map_err(ModelRepositoryError::database)?;
            let current = Model::try_from(StoredModel(previous, routes))?;
            if !current.configuration().enabled {
                return Ok(current);
            }
            let mut config = current.configuration().clone();
            config.enabled = false;
            let revised = Model::from_revision(
                organization_id,
                current.revision().context("model revision")?,
                config,
            );
            publish(connection, revised).await
        })
    }
}

async fn publish(
    connection: &PostgresConnection,
    value: Model,
) -> Result<Model, ModelRepositoryError> {
    let revision = value.revision().context("missing model revision")?;
    check_name(connection, &value).await?;
    let current = latest(database_id(value.organization_id())?)
        .filter(models::Column::ResourceId.eq(BigDecimal::from(revision.resource_id.get())))
        .one(connection)
        .await
        .map_err(ModelRepositoryError::database)?
        .ok_or(ModelRepositoryError::NotFound)?;
    let previous = database_id(revision.row_id.get())?;
    if current.id != previous {
        return Err(ModelRepositoryError::RevisionConflict);
    }
    let next = ModelRevision {
        resource_id: revision.resource_id,
        row_id: NonZeroU64::new(crate::next_id().await.context("model revision identity")?)
            .context("zero model revision identity")?,
        revision: revision
            .revision
            .checked_add(1)
            .context("model revision overflow")?,
    };
    let published =
        Model::from_revision(value.organization_id(), next, value.configuration().clone());
    store(connection, published, Some(previous)).await
}

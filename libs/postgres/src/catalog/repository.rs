use super::{
    assembly::{self, ModelRecord},
    entities::{ServiceKind, model, provider},
};
use crate::{postgres_connection::PostgresConnection, query::IntoSeaQuery};
use compallm_core::{model::ModelCatalog, persistent::DbContext, provider::ProviderCatalog};
use compallm_query::{IntoQuery, OrderBy, Pagination, Predicate, Query as Filter};
use sea_orm::{
    ColumnTrait, Condition, DbErr, EntityTrait, ExprTrait, JoinType, QueryFilter, QueryOrder,
    QuerySelect, QueryTrait, Select,
    prelude::BigDecimal,
    sea_query::{
        Alias, Expr, Func, LikeExpr, NullOrdering, Order, Query, extension::postgres::PgBinOper,
    },
};
use std::collections::HashMap;

#[derive(Default)]
pub struct CatalogRepository;

#[derive(Clone, Copy, Debug)]
pub struct CatalogScope {
    pub organization_id: u64,
    pub user_id: u64,
}

impl CatalogScope {
    fn ids(self) -> Result<(i64, i64), DbErr> {
        let organization_id = crate::to_bigint(self.organization_id)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let user_id =
            crate::to_bigint(self.user_id).map_err(|error| DbErr::Custom(error.to_string()))?;
        Ok((organization_id, user_id))
    }

    fn condition(self) -> Result<Condition, DbErr> {
        let (organization_id, user_id) = self.ids()?;
        Ok(Condition::all()
            .add(model::Column::OrganizationId.eq(organization_id))
            .add(model::Column::UserId.eq(user_id)))
    }
}

fn public_providers() -> Select<provider::Entity> {
    use provider::Column as P;
    let newer = Alias::new("newer_provider");
    let exists = Query::select()
        .expr(Expr::val(1))
        .from_as(provider::Entity, newer.clone())
        .and_where(
            Expr::col((newer.clone(), P::ResourceId))
                .eq(Expr::col((provider::Entity, P::ResourceId))),
        )
        .and_where(Expr::col((newer, P::Revision)).gt(Expr::col((provider::Entity, P::Revision))))
        .to_owned();
    provider::Entity::find()
        .filter(P::OrganizationId.is_null())
        .filter(P::UserId.is_null())
        .filter(Expr::exists(exists).not())
}

fn keyed_membership(provider_key: &str) -> sea_orm::sea_query::SelectStatement {
    provider::Entity::find()
        .select_only()
        .column(provider::Column::Id)
        .filter(provider::Column::ResourceKey.eq(provider_key))
        .filter(provider::Column::OrganizationId.is_null())
        .filter(provider::Column::UserId.is_null())
        .filter(api_key_provider())
        .into_query()
}

fn eligible_models() -> Condition {
    use model::Column as M;
    Condition::all()
        .add(M::ServiceKind.eq(ServiceKind::Llm))
        .add(M::Connections.ne(serde_json::json!({})))
}

fn api_key_provider() -> Expr {
    Expr::col((provider::Entity, provider::Column::AuthenticationOptions)).binary(
        PgBinOper::Contains,
        Expr::val(serde_json::json!([{"type": "api_key"}])),
    )
}

fn latest_models() -> Select<model::Entity> {
    use model::Column as M;
    let newer = Alias::new("newer_model");
    let exists = Query::select()
        .expr(Expr::val(1))
        .from_as(model::Entity, newer.clone())
        .and_where(
            Expr::col((newer.clone(), M::ResourceId)).eq(Expr::col((model::Entity, M::ResourceId))),
        )
        .and_where(Expr::col((newer, M::Revision)).gt(Expr::col((model::Entity, M::Revision))))
        .to_owned();
    model::Entity::find().filter(Expr::exists(exists).not())
}

fn public_model() -> Condition {
    Condition::all()
        .add(model::Column::OrganizationId.is_null())
        .add(model::Column::UserId.is_null())
}

fn model_visibility(scope: Option<CatalogScope>) -> Result<Condition, DbErr> {
    use model::Column as M;
    let public = public_model();
    let Some(scope) = scope else {
        return Ok(public);
    };
    let (organization_id, user_id) = scope.ids()?;
    let own = scope.condition()?;
    let draft = Alias::new("draft_model");
    let newer = Alias::new("newer_draft");
    let later = Query::select()
        .expr(Expr::val(1))
        .from_as(model::Entity, newer.clone())
        .and_where(
            Expr::col((newer.clone(), M::ResourceId)).eq(Expr::col((draft.clone(), M::ResourceId))),
        )
        .and_where(Expr::col((newer, M::Revision)).gt(Expr::col((draft.clone(), M::Revision))))
        .to_owned();
    let active_draft = Query::select()
        .expr(Expr::val(1))
        .from_as(model::Entity, draft.clone())
        .and_where(
            Expr::col((draft.clone(), M::Namespace)).eq(Expr::col((model::Entity, M::Namespace))),
        )
        .and_where(
            Expr::col((draft.clone(), M::ResourceKey))
                .eq(Expr::col((model::Entity, M::ResourceKey))),
        )
        .and_where(Expr::col((draft.clone(), M::OrganizationId)).eq(organization_id))
        .and_where(Expr::col((draft.clone(), M::UserId)).eq(user_id))
        .and_where(Expr::col((draft.clone(), M::Listed)).eq(true))
        .and_where(Expr::col((draft, M::BasedOnId)).is_not_null())
        .and_where(Expr::exists(later).not())
        .to_owned();
    Ok(Condition::any()
        .add(own)
        .add(public.add(Expr::exists(active_draft).not())))
}

fn renamed_filter(query: Box<dyn IntoQuery>, model: bool) -> Box<Filter> {
    fn rename(predicate: &mut Predicate, model: bool) {
        match predicate {
            Predicate::And(children) | Predicate::Or(children) => {
                for child in children {
                    rename(child, model);
                }
            }
            Predicate::Not(child) => rename(child, model),
            Predicate::Field { field, .. } if field == "id" => *field = "resource_key".into(),
            Predicate::Field { field, .. } if field == "name" && model => {
                *field = "upstream_model_id".into();
            }
            Predicate::Field { .. } => {}
        }
    }
    let mut query = query.into_query();
    rename(&mut query.predicate, model);
    Box::new(query)
}

fn contains(expression: Expr, pattern: &str) -> Expr {
    Expr::expr(Func::lower(expression)).like(LikeExpr::new(pattern).escape('!'))
}

fn filter_search(
    select: Select<provider::Entity>,
    terms: &[String],
    owner: Option<CatalogScope>,
) -> Result<Select<provider::Entity>, DbErr> {
    use model::Column as M;
    use provider::Column as P;

    let mut provider_match = Condition::all();
    let mut model_match = Condition::all();
    for term in terms {
        let escaped = term
            .replace('!', "!!")
            .replace('%', "!%")
            .replace('_', "!_");
        let pattern = format!("%{escaped}%");
        let provider_term = Condition::any()
            .add(contains(
                Expr::col((provider::Entity, P::ResourceKey)),
                &pattern,
            ))
            .add(contains(Expr::col((provider::Entity, P::Name)), &pattern));
        provider_match = provider_match.add(provider_term.clone());
        let model_term = Condition::any()
            .add(contains(
                Expr::col((model::Entity, M::ResourceKey)),
                &pattern,
            ))
            .add(contains(
                Expr::col((model::Entity, M::UpstreamModelId)),
                &pattern,
            ))
            .add(contains(
                Expr::col((model::Entity, M::DisplayName)),
                &pattern,
            ));
        model_match = model_match.add(if terms.len() == 1 {
            model_term
        } else {
            model_term.add(provider_term)
        });
    }
    let mut matches = latest_models()
        .select_only()
        .column(P::ResourceId)
        .filter(M::Listed.eq(true))
        .filter(eligible_models())
        .filter(model_visibility(owner)?)
        .filter(if terms.is_empty() {
            Condition::all()
        } else {
            Condition::any().add(provider_match).add(model_match)
        });
    QuerySelect::query(&mut matches).join(
        JoinType::InnerJoin,
        provider::Entity,
        Expr::col((provider::Entity, P::Id)).eq(Expr::col((model::Entity, M::ProviderId))),
    );
    Ok(select.filter(P::ResourceId.in_subquery(matches.into_query())))
}

impl CatalogRepository {
    pub async fn list(
        &self,
        query: Box<dyn IntoQuery>,
        pagination: Pagination,
        mut ordering: Vec<OrderBy>,
        scope: &str,
        search: Option<&str>,
        scope_owner: Option<CatalogScope>,
    ) -> Result<compallm_query::Connection<ProviderCatalog>, crate::query::QueryCompileError> {
        let context = DbContext::current().map_err(|error| DbErr::Custom(error.to_string()))?;
        let db = PostgresConnection::from_context(&context)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let terms =
            compallm_core::provider::catalog::CatalogSearch::try_from(search.unwrap_or_default())
                .map_err(|error| DbErr::Custom(error.into()))?
                .terms;
        let select = filter_search(
            public_providers().filter(api_key_provider()),
            &terms,
            scope_owner,
        )?;
        for entry in &mut ordering {
            if entry.field == "id" {
                entry.field = "resource_key".into();
            }
        }
        let scope = format!("{scope}:catalog-revisions:{terms:?}");
        let result = renamed_filter(query, false)
            .plan_page(select, pagination, ordering, 100, &scope)?
            .fetch(db)
            .await?;
        let edges = result
            .edges
            .into_iter()
            .map(|edge| {
                Ok(compallm_query::Edge {
                    cursor: edge.cursor,
                    node: ProviderCatalog::try_from(edge.node)?,
                })
            })
            .collect::<Result<_, DbErr>>()?;
        Ok(compallm_query::Connection {
            edges,
            page_info: result.page_info,
        })
    }

    pub async fn provider(&self, id: &str) -> Result<Option<ProviderCatalog>, DbErr> {
        let context = DbContext::current().map_err(|error| DbErr::Custom(error.to_string()))?;
        let db = PostgresConnection::from_context(&context)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        public_providers()
            .filter(provider::Column::ResourceKey.eq(id))
            .one(db)
            .await?
            .map(TryInto::try_into)
            .transpose()
    }

    pub async fn models(
        &self,
        provider: &str,
        query: Box<dyn IntoQuery>,
        scope: Option<CatalogScope>,
    ) -> Result<Vec<ModelCatalog>, crate::query::QueryCompileError> {
        use model::Column as M;
        let context = DbContext::current().map_err(|error| DbErr::Custom(error.to_string()))?;
        let db = PostgresConnection::from_context(&context)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let select = latest_models()
            .filter(M::ProviderId.in_subquery(keyed_membership(provider)))
            .filter(model_visibility(scope)?)
            .filter(M::Listed.eq(true))
            .filter(eligible_models())
            .order_by_asc(M::UpstreamModelId)
            .order_by_asc(M::ResourceKey);
        let rows = renamed_filter(query, true)
            .apply_to_sea_query(
                select,
                Pagination::default(),
                vec![],
                Pagination::DEFAULT_MAX_ROWS,
            )?
            .limit(None)
            .all(db)
            .await?;
        Ok(assembly::resolve(db, rows)
            .await?
            .into_iter()
            .map(ModelRecord::into_catalog)
            .collect())
    }

    pub async fn model(
        &self,
        provider: &str,
        id: &str,
        scope: Option<CatalogScope>,
    ) -> Result<Option<ModelCatalog>, DbErr> {
        let context = DbContext::current().map_err(|error| DbErr::Custom(error.to_string()))?;
        let db = PostgresConnection::from_context(&context)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let rows = model_revision(db, provider, id, scope)
            .await?
            .into_iter()
            .collect();
        Ok(assembly::resolve(db, rows)
            .await?
            .pop()
            .map(ModelRecord::into_catalog))
    }

    pub async fn personal_row(
        &self,
        provider: &str,
        id: &str,
        scope: CatalogScope,
    ) -> Result<Option<ModelRecord>, DbErr> {
        let context = DbContext::current().map_err(|error| DbErr::Custom(error.to_string()))?;
        let db = PostgresConnection::from_context(&context)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let rows = personal_revision(db, provider, id, scope)
            .await?
            .filter(|row| row.listed)
            .into_iter()
            .collect();
        Ok(assembly::resolve(db, rows).await?.pop())
    }

    pub async fn global_row(&self, provider: &str, id: &str) -> Result<Option<ModelRecord>, DbErr> {
        let context = DbContext::current().map_err(|error| DbErr::Custom(error.to_string()))?;
        let db = PostgresConnection::from_context(&context)
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let rows = model_revision(db, provider, id, None)
            .await?
            .into_iter()
            .collect();
        Ok(assembly::resolve(db, rows).await?.pop())
    }

    pub async fn save_personal(
        &self,
        value: ModelCatalog,
        scope: CatalogScope,
        base: Option<u64>,
        changed: &[String],
    ) -> Result<ModelCatalog, DbErr> {
        super::write::save(value, scope, base, changed)
            .await
            .map_err(|error| DbErr::Custom(error.to_string()))
    }

    pub async fn delete_personal(
        &self,
        provider: &str,
        id: &str,
        scope: CatalogScope,
        custom: bool,
    ) -> Result<bool, DbErr> {
        super::write::remove(provider, id, scope, custom)
            .await
            .map_err(|error| DbErr::Custom(error.to_string()))
    }
}

fn provider_model(provider: &str, id: &str) -> Select<model::Entity> {
    use model::Column as M;
    latest_models()
        .filter(M::ProviderId.in_subquery(keyed_membership(provider)))
        .filter(M::ResourceKey.eq(id))
}

pub(crate) async fn public_revision(
    db: &PostgresConnection,
    provider: &str,
) -> Result<Option<provider::Model>, DbErr> {
    public_providers()
        .filter(provider::Column::ResourceKey.eq(provider))
        .one(db)
        .await
}

pub(crate) async fn model_revision(
    db: &PostgresConnection,
    provider: &str,
    id: &str,
    scope: Option<CatalogScope>,
) -> Result<Option<model::Model>, DbErr> {
    use model::Column as M;
    provider_model(provider, id)
        .filter(model_visibility(scope)?)
        .filter(M::Listed.eq(true))
        .filter(eligible_models())
        .order_by_with_nulls(M::UserId, Order::Desc, NullOrdering::Last)
        .one(db)
        .await
}

pub(crate) async fn personal_revision(
    db: &PostgresConnection,
    provider: &str,
    id: &str,
    scope: CatalogScope,
) -> Result<Option<model::Model>, DbErr> {
    provider_model(provider, id)
        .filter(scope.condition()?)
        .one(db)
        .await
}

pub(crate) async fn load_models(
    db: &PostgresConnection,
    ids: &[BigDecimal],
) -> Result<HashMap<BigDecimal, ModelCatalog>, DbErr> {
    let rows = model::Entity::find()
        .filter(model::Column::Id.is_in(ids.iter().cloned()))
        .all(db)
        .await?;
    Ok(assembly::resolve(db, rows)
        .await?
        .into_iter()
        .map(|row| (BigDecimal::from(row.row_id), row.catalog))
        .collect())
}

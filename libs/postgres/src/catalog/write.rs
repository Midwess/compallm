use super::{
    assembly::{self, CUSTOM_FIELDS},
    entities::{
        BillingUnit, Capability, CurrencyCode, Operation, ServiceKind, UsageMeter, capability,
        default_source, model, price_book, provider, rate, rule,
    },
    repository::{CatalogScope, personal_revision, public_revision},
};
use crate::postgres_connection::PostgresConnection;
use compallm_core::{
    catalog::ModelCatalog,
    catalog::configuration::*,
    persistent::{DbContext, db_context},
};
use sea_orm::{
    ActiveEnum, ActiveModelTrait, ColumnTrait, ConnectionTrait, DbErr, EntityTrait, ExprTrait,
    QueryFilter, QueryOrder, Set,
    prelude::BigDecimal,
    sea_query::{Alias, Func, Query},
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub(crate) enum WriteError {
    #[error(transparent)]
    Database(#[from] DbErr),
    #[error(transparent)]
    Connection(#[from] compallm_core::persistent::ConnectionError),
}

async fn lock(
    db: &PostgresConnection,
    provider: &str,
    model: &str,
    scope: CatalogScope,
) -> Result<(), DbErr> {
    use sha2::{Digest, Sha256};
    let bytes = Sha256::digest(format!(
        "catalog:{}:{}:{provider}:{model}",
        scope.organization_id, scope.user_id
    ));
    let key = i64::from_be_bytes(bytes[..8].try_into().expect("SHA-256 is 32 bytes"));
    db.query_one(
        &Query::select()
            .expr(Func::cust(Alias::new("pg_advisory_xact_lock")).arg(key))
            .to_owned(),
    )
    .await?;
    Ok(())
}

pub(crate) async fn new_id(db: &PostgresConnection) -> Result<i64, DbErr> {
    db.query_one(
        &Query::select()
            .expr(
                Func::cust(Alias::new("nextval")).arg(
                    sea_orm::sea_query::Expr::val("public.catalog_row_id_seq")
                        .cast_as(Alias::new("regclass")),
                ),
            )
            .to_owned(),
    )
    .await?
    .ok_or_else(|| DbErr::Custom("catalog ID unavailable".into()))?
    .try_get_by_index::<i64>(0)
}

#[db_context::current]
pub(crate) async fn save(
    value: ModelCatalog,
    scope: CatalogScope,
    base: Option<u64>,
    changed: &[String],
) -> Result<ModelCatalog, WriteError> {
    compallm_core::transaction!(db, {
        let transaction = DbContext::current()?;
        let connection = PostgresConnection::from_context(&transaction)?;
        let provider = &value.provider_catalog_id;
        lock(connection, provider, &value.id, scope).await?;
        let existing = personal_revision(connection, provider, &value.id, scope).await?;
        let current = existing.as_ref().filter(|row| row.listed);
        let base_id = base
            .map(crate::to_bigint)
            .transpose()
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let source = existing
            .as_ref()
            .and_then(|row| row.based_on_id)
            .or(base_id);
        let base = match source {
            Some(id) => Some(
                model::Entity::find_by_id(id)
                    .filter(model::Column::OrganizationId.is_null())
                    .filter(model::Column::UserId.is_null())
                    .filter(model::Column::ResourceKey.eq(&value.id))
                    .one(connection)
                    .await?
                    .ok_or_else(|| DbErr::RecordNotFound("base catalog model".into()))?,
            ),
            None => None,
        };
        let base_snapshot = current.or(base.as_ref());
        let parent_id = match base_snapshot {
            Some(row) => row.provider_id,
            None => {
                public_revision(connection, provider)
                    .await?
                    .ok_or_else(|| DbErr::RecordNotFound("catalog provider".into()))?
                    .id
            }
        };
        let value = if let Some(row) = current {
            let mut current = assembly::resolve(connection, vec![row.clone()])
                .await?
                .pop()
                .expect("one row returns one catalog projection")
                .catalog;
            apply_changed(&mut current, value, changed);
            current
        } else {
            value
        };
        value
            .validate_configuration()
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        let organization =
            crate::to_bigint(scope.organization_id).map_err(|e| DbErr::Custom(e.to_string()))?;
        let actor = crate::to_bigint(scope.user_id).map_err(|e| DbErr::Custom(e.to_string()))?;
        let snapshot = Snapshot {
            owner: (Some(organization), Some(actor)),
            provider: parent_id,
            namespace: None,
            value: &value,
            previous: existing.as_ref(),
            base: base_snapshot,
            origin: base.as_ref().map(|row| row.id),
            rule_source: base.as_ref(),
            changed,
        };
        let row = insert_snapshot(connection, snapshot).await?;
        Ok::<_, WriteError>(
            assembly::resolve(connection, vec![row])
                .await?
                .pop()
                .expect("one row returns one catalog projection")
                .catalog,
        )
    })
}

#[db_context::current]
pub(crate) async fn remove(
    provider: &str,
    key: &str,
    scope: CatalogScope,
    custom: bool,
) -> Result<bool, WriteError> {
    compallm_core::transaction!(db, {
        let transaction = DbContext::current()?;
        let connection = PostgresConnection::from_context(&transaction)?;
        lock(connection, provider, key, scope).await?;
        let Some(row) = personal_revision(connection, provider, key, scope).await? else {
            return Ok(false);
        };
        if !row.listed || row.based_on_id.is_none() != custom {
            return Ok(false);
        }
        let revision = row.revision + 1;
        let mut removed: model::ActiveModel = row.into();
        removed.id = Set(new_id(connection).await?);
        removed.revision = Set(revision);
        removed.listed = Set(false);
        removed.insert(connection).await?;
        Ok::<_, WriteError>(true)
    })
}

pub(crate) async fn install_model(
    db: &PostgresConnection,
    value: &ModelCatalog,
    parent: &provider::Model,
    organization_id: i64,
    base_catalog_model_id: Option<i64>,
    reuse_lineage: bool,
) -> Result<i64, DbErr> {
    let base = match base_catalog_model_id {
        Some(id) => Some(
            model::Entity::find_by_id(id)
                .one(db)
                .await?
                .ok_or_else(|| DbErr::RecordNotFound("catalog model revision".into()))?,
        ),
        None => None,
    };
    if parent.organization_id != Some(organization_id) || parent.user_id.is_some() {
        return Err(DbErr::RecordNotFound(
            "installed catalog provider revision".into(),
        ));
    }
    if let Some(base) = &base {
        if base
            .organization_id
            .is_some_and(|owner| owner != organization_id)
        {
            return Err(DbErr::RecordNotFound("catalog model revision".into()));
        }
        let origin = parent
            .based_on_id
            .as_ref()
            .ok_or_else(|| DbErr::RecordNotFound("provider catalog lineage".into()))?;
        if origin != &base.provider_id {
            let ids = [*origin, base.provider_id];
            let providers = provider::Entity::find()
                .filter(provider::Column::Id.is_in(ids))
                .all(db)
                .await?;
            if providers.len() != 2 || providers[0].resource_id != providers[1].resource_id {
                return Err(DbErr::RecordNotFound(
                    "catalog model provider lineage".into(),
                ));
            }
        }
    }
    let mut value = value.clone();
    if value.id.is_empty() {
        value.id.clone_from(&value.name);
    }
    let namespace = format!("installed-{}", parent.resource_id);
    let previous = if reuse_lineage {
        model::Entity::find()
            .filter(model::Column::Namespace.eq(&namespace))
            .filter(model::Column::OrganizationId.eq(organization_id))
            .filter(model::Column::UserId.is_null())
            .filter(model::Column::ResourceKey.eq(&value.id))
            .order_by_desc(model::Column::Revision)
            .one(db)
            .await?
    } else {
        None
    };
    let changed = [
        ("inputPriceEnabled", "input_price"),
        ("outputPriceEnabled", "output_price"),
        ("cachedPriceEnabled", "cached_price"),
    ]
    .into_iter()
    .filter(|(flag, _)| value.custom_fields.contains(*flag))
    .map(|(_, field)| field.to_owned())
    .collect::<Vec<_>>();
    let snapshot = Snapshot {
        owner: (Some(organization_id), None),
        provider: parent.id,
        namespace: Some(namespace),
        value: &value,
        previous: previous.as_ref(),
        base: base.as_ref(),
        origin: base.as_ref().and_then(|row| {
            if row.user_id.is_some() {
                row.based_on_id
            } else {
                Some(row.id)
            }
        }),
        rule_source: base.as_ref(),
        changed: &changed,
    };
    Ok(insert_snapshot(db, snapshot).await?.id)
}

pub(crate) async fn revise_installed_model(
    db: &PostgresConnection,
    id: i64,
    value: &ModelCatalog,
    changed: &[String],
) -> Result<i64, DbErr> {
    let previous = model::Entity::find_by_id(id)
        .one(db)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("installed model definition".into()))?;
    let snapshot = Snapshot {
        owner: (previous.organization_id, None),
        provider: previous.provider_id,
        namespace: Some(previous.namespace.clone()),
        value,
        previous: Some(&previous),
        base: Some(&previous),
        origin: previous.based_on_id,
        rule_source: Some(&previous),
        changed,
    };
    Ok(insert_snapshot(db, snapshot).await?.id)
}

fn apply_changed(current: &mut ModelCatalog, submitted: ModelCatalog, changed: &[String]) {
    let contains = |field: &str| changed.iter().any(|value| value == field);
    if contains("name") {
        current.name = submitted.name;
    }
    if contains("path") {
        current.connections = submitted.connections;
    }
    if contains("headers") {
        current.headers = submitted.headers;
    }
    if contains("body_defaults") {
        current.body_defaults = submitted.body_defaults;
    }
    if contains("limits") {
        current.limits = submitted.limits;
        if let CapabilitySupport::Supported { configuration, .. } = &mut current.text.input {
            configuration.max_tokens = submitted
                .text
                .input
                .configuration()
                .and_then(|v| v.max_tokens);
        }
        if let CapabilitySupport::Supported { configuration, .. } = &mut current.text.output {
            configuration.max_tokens = submitted
                .text
                .output
                .configuration()
                .and_then(|v| v.max_tokens);
        }
    }
    if contains("capabilities") {
        current.vision = submitted.vision;
        current.pdf = submitted.pdf;
        current.audio = submitted.audio;
        current.video = submitted.video;
        current.image_generation = submitted.image_generation;
        current.tools = submitted.tools;
        current.structured_output = submitted.structured_output;
        current.search = submitted.search;
    }
    if (contains("capabilities") || contains("effort_mapping"))
        && let CapabilitySupport::Supported { configuration, .. } = &mut current.text.output
    {
        configuration.thinking = submitted
            .text
            .output
            .configuration()
            .map(|v| v.thinking.clone())
            .unwrap_or_default();
    }
    if (contains("input_price") || contains("cached_price"))
        && let CapabilitySupport::Supported { pricing, .. } = &mut current.text.input
    {
        let new = submitted.text.input.pricing().cloned();
        if let Some(CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(
            CapabilityRates::Token(rate),
        ))) = pricing
            && let Some(CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(
                CapabilityRates::Token(new_rate),
            ))) = new.as_ref()
        {
            if contains("input_price") {
                rate.rate = new_rate.rate.clone();
            }
            if contains("cached_price") {
                rate.cache = new_rate.cache.clone();
            }
        } else {
            *pricing = new;
        }
    }
    if contains("output_price")
        && let CapabilitySupport::Supported { pricing, .. } = &mut current.text.output
    {
        *pricing = submitted.text.output.pricing().cloned();
    }
    for (flag, _) in CUSTOM_FIELDS {
        let touched = match flag {
            "inputPriceEnabled" => contains("input_price"),
            "outputPriceEnabled" => contains("output_price"),
            "cachedPriceEnabled" => contains("cached_price"),
            _ => contains("limits"),
        };
        if touched {
            if submitted.custom_fields.contains(flag) {
                current.custom_fields.insert(flag.into());
            } else {
                current.custom_fields.remove(flag);
            }
        }
    }
}

struct Snapshot<'a> {
    owner: (Option<i64>, Option<i64>),
    provider: i64,
    namespace: Option<String>,
    value: &'a ModelCatalog,
    previous: Option<&'a model::Model>,
    base: Option<&'a model::Model>,
    origin: Option<i64>,
    rule_source: Option<&'a model::Model>,
    changed: &'a [String],
}

async fn insert_snapshot(
    db: &PostgresConnection,
    snapshot: Snapshot<'_>,
) -> Result<model::Model, DbErr> {
    let Snapshot {
        owner,
        provider,
        namespace,
        value,
        previous,
        base,
        origin,
        rule_source,
        changed,
    } = snapshot;
    let id = new_id(db).await?;
    let mut row: model::ActiveModel = base.cloned().map(Into::into).unwrap_or_default();
    let namespace = match namespace {
        Some(namespace) => namespace,
        None => {
            provider::Entity::find_by_id(provider)
                .one(db)
                .await?
                .ok_or_else(|| DbErr::RecordNotFound("catalog provider revision".into()))?
                .namespace
        }
    };
    row.id = Set(id);
    row.resource_id = Set(previous.map_or(id, |row| row.resource_id));
    row.revision = Set(previous.map_or(1, |v| v.revision + 1));
    row.provider_id = Set(provider);
    row.namespace = Set(namespace);
    row.resource_key = Set(value.id.clone());
    row.based_on_id = Set(origin);
    row.use_id = Set(None);
    row.definition = Set(None);
    row.organization_id = Set(owner.0);
    row.user_id = Set(owner.1);
    row.listed = Set(true);
    row.upstream_model_id = Set(value.name.clone());
    row.display_name = Set(value.display_name.clone());
    row.description = Set(value.description.clone());
    row.service_kind = Set(value
        .service_kind
        .map(|v| ServiceKind::try_from_value(&String::from(v)))
        .transpose()?);
    row.connections = Set(assembly::encode(&value.connections)?);
    row.headers = Set(assembly::encode(&value.headers)?);
    row.body_defaults = Set(assembly::encode(&value.body_defaults)?);
    let parameters = if base.is_none_or(|row| row.upstream_model_id == value.name) {
        assembly::encode(&value.request_parameters)?
    } else {
        json!({})
    };
    let has_parameters = parameters
        .as_object()
        .is_some_and(|values| !values.is_empty());
    row.request_parameters = Set(parameters);
    row.schedules = Set((!value.schedules.is_empty())
        .then(|| assembly::encode(&value.schedules))
        .transpose()?);
    if base.is_none() || (owner.0.is_some() && owner.1.is_none()) {
        row.operations = Set(Some(
            value
                .connections
                .keys()
                .map(|protocol| match protocol {
                    Protocol::OpenaiResponses => Operation::Responses,
                    _ => Operation::Chat,
                })
                .collect(),
        ));
    }
    let mut fields = base.map(|row| row.set_fields.clone()).unwrap_or_default();
    fields.retain(|field| !field.starts_with("override."));
    if !has_parameters {
        fields.retain(|field| !field.starts_with("request.parameters"));
    }
    if owner.1.is_some() {
        for (flag, path) in CUSTOM_FIELDS {
            if value.custom_fields.contains(flag) {
                fields.push(format!("override.{path}"));
            }
        }
    }
    for (present, field) in [
        (true, "model"),
        (value.limits.context_tokens.is_some(), "limits.context"),
        (
            value
                .text
                .input
                .configuration()
                .is_some_and(|v| v.max_tokens.is_some()),
            "limits.input",
        ),
        (
            value
                .text
                .output
                .configuration()
                .is_some_and(|v| v.max_tokens.is_some()),
            "limits.output",
        ),
        (
            changed.iter().any(|value| value == "headers"),
            "request.headers",
        ),
        (
            changed.iter().any(|value| value == "body_defaults"),
            "request.body",
        ),
    ] {
        if present && !fields.iter().any(|value| value == field) {
            fields.push(field.into());
        }
    }
    row.set_fields = Set(fields);
    row.price_book_id = Set(write_base_price(db, base, owner, value, changed).await?);
    let row = row.insert(db).await?;
    write_capabilities(db, value, base, row.id, changed).await?;
    if let Some(base) = rule_source {
        copy_rules(db, base, row.id, owner, value).await?;
    }
    if let Some(base) = base {
        copy_default_sources(
            db,
            (default_source::Column::CatalogModelId, base.id),
            row.id,
        )
        .await?;
    }
    Ok(row)
}

fn fixed(pricing: Option<&CapabilityPricing>) -> Option<&CapabilityTokenRate> {
    match pricing {
        Some(CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(CapabilityRates::Token(
            value,
        )))) => Some(value),
        _ => None,
    }
}

async fn write_base_price(
    db: &PostgresConnection,
    base: Option<&model::Model>,
    owner: (Option<i64>, Option<i64>),
    model: &ModelCatalog,
    changed: &[String],
) -> Result<Option<i64>, DbErr> {
    let parent = match base.and_then(|row| row.price_book_id) {
        Some(id) => price_book::Entity::find_by_id(id).one(db).await?,
        None => None,
    };
    let mut rows = match &parent {
        Some(row) => {
            rate::Entity::find()
                .filter(rate::Column::PriceBookId.eq(row.id))
                .all(db)
                .await?
        }
        None => Vec::new(),
    };
    let input = fixed(model.text.input.pricing());
    let cached = input.and_then(|rate| match rate.cache.as_ref() {
        Some(CachePricing::SeparateRate(cache)) => Some(&cache.rate),
        _ => None,
    });
    let output = fixed(model.text.output.pricing());
    let mut replacements = Vec::new();
    for (field, meter, selected) in [
        (
            "input_price",
            UsageMeter::UncachedInputTokens,
            input.map(|rate| &rate.rate),
        ),
        (
            "output_price",
            UsageMeter::OutputTokens,
            output.map(|rate| &rate.rate),
        ),
        ("cached_price", UsageMeter::CacheReadTokens, cached),
    ] {
        if base.is_none() || changed.iter().any(|value| value == field) {
            rows.retain(|row| row.meter != meter);
            if let Some(selected) = selected {
                replacements.push((meter, selected));
            }
        }
    }
    if parent.is_none() && replacements.is_empty() {
        return Ok(None);
    }

    let book = price_book::ActiveModel {
        name: Set(model.name.clone()),
        organization_id: Set(owner.0),
        user_id: Set(owner.1),
        explicit_unknown: Set(
            replacements.is_empty() && parent.as_ref().is_some_and(|row| row.explicit_unknown)
        ),
        source_id: Set(parent.as_ref().and_then(|row| row.source_id)),
        ..Default::default()
    }
    .insert(db)
    .await?;

    let mut values = active_rates(rows, book.id);
    for (meter, rate) in replacements {
        let currency = rate
            .currency
            .as_ref()
            .map(CurrencyCode::try_from_value)
            .transpose()?;
        let amount = rate
            .amount
            .map(|amount| amount.to_string().parse::<BigDecimal>())
            .transpose()
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        if let (Some(amount), Some(quantity), Some(currency)) = (amount, rate.quantity, currency) {
            values.push(rate::ActiveModel {
                price_book_id: Set(book.id),
                meter: Set(meter),
                amount: Set(Some(amount)),
                per_quantity: Set(Some(BigDecimal::from(quantity))),
                unit: Set(BillingUnit::Token),
                currency: Set(Some(currency)),
                estimate: Set(false),
                source_id: Set(None),
                note: Set(None),
                ..Default::default()
            });
        }
    }
    if !values.is_empty() {
        rate::Entity::insert_many(values)
            .exec_without_returning(db)
            .await?;
    }
    if let Some(parent) = parent {
        copy_default_sources(
            db,
            (default_source::Column::PriceBookId, parent.id),
            book.id,
        )
        .await?;
    }
    Ok(Some(book.id))
}

fn active_rates(rows: Vec<rate::Model>, book: i64) -> Vec<rate::ActiveModel> {
    rows.into_iter()
        .map(|row| {
            let mut value: rate::ActiveModel = row.into();
            value.id = sea_orm::NotSet;
            value.price_book_id = Set(book);
            value
        })
        .collect()
}

async fn copy_rules(
    db: &PostgresConnection,
    parent: &model::Model,
    model_id: i64,
    owner: (Option<i64>, Option<i64>),
    value: &ModelCatalog,
) -> Result<(), DbErr> {
    let overridden_meters: Vec<_> = if owner.1.is_some() {
        [
            ("inputPriceEnabled", UsageMeter::UncachedInputTokens),
            ("outputPriceEnabled", UsageMeter::OutputTokens),
            ("cachedPriceEnabled", UsageMeter::CacheReadTokens),
        ]
        .into_iter()
        .filter(|(key, _)| value.custom_fields.contains(*key))
        .map(|(_, meter)| meter)
        .collect()
    } else {
        Vec::new()
    };
    let mut copied = Vec::new();
    for mut item in rule::Entity::find()
        .filter(rule::Column::CatalogModelId.eq(parent.id))
        .all(db)
        .await?
    {
        let book = match &item.then_price_book_id {
            Some(id) => copy_rule_price(db, *id, owner, &overridden_meters).await?,
            None => None,
        };
        let had_price_changes =
            item.then_price_book_id.is_some() || !item.remove_price_rates.is_empty();
        item.remove_price_rates
            .retain(|meter| !overridden_meters.contains(meter));
        if had_price_changes
            && book.is_none()
            && item.remove_price_rates.is_empty()
            && item.then_changes == json!({})
        {
            continue;
        }
        let mut active: rule::ActiveModel = item.into();
        active.id = sea_orm::NotSet;
        active.catalog_model_id = Set(Some(model_id));
        active.then_price_book_id = Set(book);
        copied.push(active);
    }
    if !copied.is_empty() {
        rule::Entity::insert_many(copied)
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

async fn copy_rule_price(
    db: &PostgresConnection,
    id: i64,
    owner: (Option<i64>, Option<i64>),
    excluded: &[UsageMeter],
) -> Result<Option<i64>, DbErr> {
    let parent = price_book::Entity::find_by_id(id)
        .one(db)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("catalog rule price book".into()))?;
    if excluded.is_empty() && parent.user_id.is_none() {
        return Ok(Some(parent.id));
    }
    let rows = rate::Entity::find()
        .filter(rate::Column::PriceBookId.eq(id))
        .all(db)
        .await?;
    let old_len = rows.len();
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| !excluded.contains(&row.meter))
        .collect();
    if old_len > 0 && rows.is_empty() {
        return Ok(None);
    }
    if old_len == rows.len() && parent.user_id.is_none() {
        return Ok(Some(parent.id));
    }
    let mut book: price_book::ActiveModel = parent.into();
    book.id = sea_orm::NotSet;
    book.organization_id = Set(owner.0);
    book.user_id = Set(owner.1);
    let book = book.insert(db).await?;
    if !rows.is_empty() {
        rate::Entity::insert_many(active_rates(rows, book.id))
            .exec_without_returning(db)
            .await?;
    }
    copy_default_sources(db, (default_source::Column::PriceBookId, id), book.id).await?;
    Ok(Some(book.id))
}

async fn copy_default_sources(
    db: &PostgresConnection,
    (owner, parent_id): (default_source::Column, i64),
    id: i64,
) -> Result<(), DbErr> {
    let mut copied = Vec::new();
    for item in default_source::Entity::find()
        .filter(owner.eq(parent_id))
        .all(db)
        .await?
    {
        let mut active: default_source::ActiveModel = item.into();
        active.id = sea_orm::NotSet;
        match owner {
            default_source::Column::PriceBookId => active.price_book_id = Set(Some(id)),
            _ => active.catalog_model_id = Set(Some(id)),
        }
        copied.push(active);
    }
    if !copied.is_empty() {
        default_source::Entity::insert_many(copied)
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

async fn write_capabilities(
    db: &PostgresConnection,
    value: &ModelCatalog,
    base: Option<&model::Model>,
    model_id: i64,
    changed: &[String],
) -> Result<(), DbErr> {
    let mut values = match base {
        Some(row) => capability::Entity::find()
            .filter(capability::Column::ModelId.eq(row.id))
            .all(db)
            .await?
            .into_iter()
            .map(|row| {
                let capability = row.capability;
                let mut active: capability::ActiveModel = row.into();
                active.model_id = Set(model_id);
                (capability, active)
            })
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };
    let replaces_capabilities = changed.iter().any(|v| v == "capabilities");
    let supported = value.supported_capabilities();
    for (core, db) in [
        (
            compallm_core::catalog::configuration::Capability::Text,
            Capability::Text,
        ),
        (
            compallm_core::catalog::configuration::Capability::Vision,
            Capability::Vision,
        ),
        (
            compallm_core::catalog::configuration::Capability::Pdf,
            Capability::Pdf,
        ),
        (
            compallm_core::catalog::configuration::Capability::Audio,
            Capability::Audio,
        ),
        (
            compallm_core::catalog::configuration::Capability::AudioGeneration,
            Capability::AudioGeneration,
        ),
        (
            compallm_core::catalog::configuration::Capability::Video,
            Capability::Video,
        ),
        (
            compallm_core::catalog::configuration::Capability::ImageGeneration,
            Capability::ImageGeneration,
        ),
        (
            compallm_core::catalog::configuration::Capability::Search,
            Capability::Search,
        ),
        (
            compallm_core::catalog::configuration::Capability::Reasoning,
            Capability::Reasoning,
        ),
        (
            compallm_core::catalog::configuration::Capability::ToolCall,
            Capability::ToolCall,
        ),
        (
            compallm_core::catalog::configuration::Capability::ForcedToolChoice,
            Capability::ForcedToolChoice,
        ),
        (
            compallm_core::catalog::configuration::Capability::StructuredOutput,
            Capability::StructuredOutput,
        ),
    ] {
        if supported.contains(&core) {
            if !values.iter().any(|(candidate, _)| *candidate == db) {
                values.push((
                    db,
                    capability::ActiveModel {
                        model_id: Set(model_id),
                        capability: Set(db),
                        configuration: Set(json!({})),
                        ..Default::default()
                    },
                ));
            }
        } else if replaces_capabilities {
            values.retain(|(candidate, _)| *candidate != db);
        }
    }
    if (changed.iter().any(|v| v == "effort_mapping") || base.is_none())
        && let Some((_, reasoning)) = values
            .iter_mut()
            .find(|(key, _)| *key == Capability::Reasoning)
        && let Some(thinking) = value
            .text
            .output
            .configuration()
            .and_then(|v| v.thinking.configuration())
    {
        let mut configuration = reasoning.configuration.take().unwrap_or_else(|| json!({}));
        let config = configuration
            .as_object_mut()
            .ok_or_else(|| DbErr::Custom("invalid stored capability configuration".into()))?;
        config.insert(
            "effortMapping".into(),
            assembly::encode(&thinking.effort_mapping)?,
        );
        config.insert(
            "defaultEffort".into(),
            assembly::encode(thinking.default_effort)?,
        );
        if let Some(budget) = &thinking.budget {
            reasoning.min_thinking_tokens = Set(budget.min_tokens.map(i64::from));
            reasoning.max_thinking_tokens = Set(Some(i64::from(budget.max_tokens)));
        } else if matches!(
            reasoning.max_thinking_tokens,
            Set(Some(_)) | sea_orm::Unchanged(Some(_))
        ) {
            reasoning.min_thinking_tokens = Set(None);
            reasoning.max_thinking_tokens = Set(None);
        }
        reasoning.configuration = Set(configuration);
    }
    let mut values: Vec<_> = values.into_iter().map(|(_, value)| value).collect();
    set_capability_limits(&mut values, model_id, &value.token_limits());
    if !values.is_empty() {
        capability::Entity::insert_many(values)
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

pub(crate) fn set_capability_limits(
    rows: &mut Vec<capability::ActiveModel>,
    model_id: i64,
    limits: &ModelLimits,
) {
    rows.retain(|row| *row.capability.as_ref() != Capability::TokenLimits);
    for row in rows.iter_mut() {
        row.context_window = Set(None);
        row.max_input_tokens = Set(None);
        row.max_output_tokens = Set(None);
        row.min_output_tokens = Set(None);
    }
    let owner = std::iter::once(Capability::Text)
        .chain(
            (limits.max_output_tokens.is_none() && limits.min_output_tokens.is_none())
                .then_some(Capability::Embedding),
        )
        .find_map(|kind| rows.iter().position(|row| *row.capability.as_ref() == kind));
    let row = if let Some(index) = owner {
        &mut rows[index]
    } else if limits != &ModelLimits::default() {
        rows.push(capability::ActiveModel {
            model_id: Set(model_id),
            capability: Set(Capability::TokenLimits),
            configuration: Set(json!({})),
            ..Default::default()
        });
        rows.last_mut().expect("token limits row was inserted")
    } else {
        return;
    };
    row.context_window = Set(limits.context_tokens.map(i64::from));
    row.max_input_tokens = Set(limits.max_input_tokens.map(i64::from));
    row.max_output_tokens = Set(limits.max_output_tokens.map(i64::from));
    row.min_output_tokens = Set(limits.min_output_tokens.map(i64::from));
}

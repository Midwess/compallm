use std::{num::NonZeroU64, str::FromStr, sync::Arc};

use anyhow::Context;
use compallm_core::{
    facing_models::router::{RetryPolicy, Route, Router},
    integrated::{IntegratedModel, IntegratedProvider},
    persistent::facing_model::FacingModelRepositoryError,
};
use sea_orm::{ActiveEnum, Set, prelude::BigDecimal};
use serde::de::DeserializeOwned;

use crate::{
    catalog::entities::Capability,
    schema::{router_routes, routers},
};

pub(crate) struct StoredRouter(pub routers::Model, pub Vec<Route>);

impl TryFrom<StoredRouter> for Router {
    type Error = FacingModelRepositoryError;

    fn try_from(StoredRouter(row, routes): StoredRouter) -> Result<Self, Self::Error> {
        let id = NonZeroU64::new(crate::from_bigint(row.id).context("router identity")?)
            .context("zero router identity")?;
        let organization =
            crate::from_bigint(row.organization_id).context("organization identity")?;
        let mut router =
            Self::new(id, organization, routes).context("router ownership mismatch")?;
        router.selection_strategy = row.selection_strategy.map(decode).transpose()?;
        router.required_capabilities = row
            .required_capabilities
            .unwrap_or_default()
            .into_iter()
            .map(decode)
            .collect::<Result<_, _>>()?;
        router.retry = RetryPolicy {
            errors: row
                .retry_errors
                .unwrap_or_default()
                .into_iter()
                .map(decode)
                .collect::<Result<_, _>>()?,
            max_attempts: row
                .max_attempts
                .map(u32::try_from)
                .transpose()
                .context("max attempts")?,
            retries_per_target: row
                .retries_per_target
                .map(u32::try_from)
                .transpose()
                .context("retries per target")?,
            timeout_ms: row
                .timeout_ms
                .map(u32::try_from)
                .transpose()
                .context("retry timeout")?,
            after_response_started: row.after_response_started.map(decode).transpose()?,
        };
        Ok(router)
    }
}

impl TryFrom<(&Router, i64)> for routers::ActiveModel {
    type Error = FacingModelRepositoryError;

    fn try_from((router, facing_model_revision_id): (&Router, i64)) -> Result<Self, Self::Error> {
        let retry = &router.retry;
        Ok(Self {
            id: Set(crate::to_bigint(router.id().get()).context("router identity")?),
            organization_id: Set(
                crate::to_bigint(router.organization_id()).context("organization identity")?
            ),
            facing_model_revision_id: Set(facing_model_revision_id),
            selection_strategy: Set(router
                .selection_strategy
                .map(|value| routers::SelectionStrategy::try_from_value(&value.as_str().to_owned()))
                .transpose()
                .context("selection strategy")?),
            required_capabilities: Set(Some(
                router
                    .required_capabilities
                    .iter()
                    .map(|value| Capability::try_from_value(&value.as_str().to_owned()))
                    .collect::<Result<_, _>>()
                    .context("required capabilities")?,
            )),
            retry_errors: Set(Some(
                retry
                    .errors
                    .iter()
                    .map(|value| routers::RetryError::try_from_value(&value.as_str().to_owned()))
                    .collect::<Result<_, _>>()
                    .context("retry errors")?,
            )),
            max_attempts: Set(retry
                .max_attempts
                .map(i32::try_from)
                .transpose()
                .context("max attempts")?),
            retries_per_target: Set(retry
                .retries_per_target
                .map(i32::try_from)
                .transpose()
                .context("retries per target")?),
            timeout_ms: Set(retry
                .timeout_ms
                .map(i32::try_from)
                .transpose()
                .context("retry timeout")?),
            after_response_started: Set(retry
                .after_response_started
                .map(|value| {
                    routers::RetryAfterResponseStarted::try_from_value(&value.as_str().to_owned())
                })
                .transpose()
                .context("stream retry policy")?),
        })
    }
}

fn decode<E: ActiveEnum<Value = String>, T: DeserializeOwned>(value: E) -> anyhow::Result<T> {
    Ok(serde_json::from_value(value.to_value().into())?)
}

pub(crate) struct StoredRoute(
    pub router_routes::Model,
    pub Arc<IntegratedProvider>,
    pub Arc<IntegratedModel>,
);

impl TryFrom<StoredRoute> for Route {
    type Error = FacingModelRepositoryError;

    fn try_from(StoredRoute(row, provider, model): StoredRoute) -> Result<Self, Self::Error> {
        let id = NonZeroU64::new(crate::from_bigint(row.id).context("route identity")?)
            .context("zero route identity")?;
        let weight = row
            .weight
            .map(|weight| weight.to_plain_string().parse())
            .transpose()
            .context("route weight")?;
        Ok(
            Self::new(id, row.name, row.priority, weight, provider, model)
                .context("route integration does not contain its model")?,
        )
    }
}

impl TryFrom<(&Route, i64, i64)> for router_routes::ActiveModel {
    type Error = FacingModelRepositoryError;

    fn try_from((route, router_id, id): (&Route, i64, i64)) -> Result<Self, Self::Error> {
        Ok(Self {
            id: Set(id),
            router_id: Set(router_id),
            integrated_model_id: Set(
                crate::to_bigint(route.model().id()).context("integrated model identity")?
            ),
            name: Set(route.name.clone()),
            priority: Set(route.priority),
            weight: Set(route
                .weight
                .map(|weight| BigDecimal::from_str(&weight.to_string()))
                .transpose()
                .context("route weight")?),
            unavailable_until: sea_orm::NotSet,
        })
    }
}

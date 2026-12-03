use std::{num::NonZeroU64, str::FromStr};

use anyhow::Context;
use compallm_core::{
    catalog as domain,
    model::{Model, ModelConfiguration, ModelRevision, ModelTarget, RetryPolicy},
    persistent::model::ModelRepositoryError,
};
use sea_orm::{ActiveEnum, Set, prelude::BigDecimal};
use serde::de::DeserializeOwned;

use crate::{
    catalog::entities::Capability,
    schema::{model_router, models},
};

fn decode<E: ActiveEnum<Value = String>, T: DeserializeOwned>(
    value: E,
) -> Result<T, anyhow::Error> {
    Ok(serde_json::from_value(value.to_value().into())?)
}

fn number(value: BigDecimal) -> Result<u64, anyhow::Error> {
    Ok(value.to_string().parse()?)
}

fn positive(value: u64) -> Result<NonZeroU64, anyhow::Error> {
    NonZeroU64::new(value).context("zero identity or revision")
}

pub(crate) struct StoredModel(pub models::Model, pub Vec<model_router::Model>);

impl TryFrom<StoredModel> for Model {
    type Error = ModelRepositoryError;

    fn try_from(StoredModel(row, targets): StoredModel) -> Result<Self, Self::Error> {
        let identity = ModelRevision {
            resource_id: positive(number(row.resource_id)?)?,
            row_id: positive(crate::from_bigint(row.id).context("model revision identity")?)?,
            revision: positive(number(row.revision)?)?,
        };
        let configuration = ModelConfiguration {
            name: row.name,
            enabled: row.enabled,
            catalog_id: row.model_catalog_id.map(number).transpose()?,
            price_book_id: row.price_book_id.map(number).transpose()?,
            selection_strategy: row.selection_strategy.map(decode).transpose()?,
            required_capabilities: row
                .required_capabilities
                .unwrap_or_default()
                .into_iter()
                .map(decode)
                .collect::<Result<_, _>>()?,
            retry: RetryPolicy {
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
            },
            unknown_cost_policy: row.unknown_cost_policy.map(decode).transpose()?,
            estimated_cost_policy: row.estimated_cost_policy.map(decode).transpose()?,
            targets: targets
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
        };
        Ok(Self::from_revision(
            crate::from_bigint(row.organization_id).context("organization identity")?,
            identity,
            configuration,
        ))
    }
}

impl TryFrom<model_router::Model> for ModelTarget {
    type Error = ModelRepositoryError;

    fn try_from(row: model_router::Model) -> Result<Self, Self::Error> {
        Ok(Self {
            name: row.name,
            provider_id: crate::from_bigint(row.integrated_provider_id)
                .context("route provider identity")?,
            installed_model_id: crate::from_bigint(row.target_id)
                .context("route target identity")?,
            installed: row.integrated_provider_model_id.is_some(),
            model_catalog_id: number(row.model_catalog_id)?,
            priority: row.priority,
            weight: row
                .weight
                .map(|weight| weight.to_string().parse())
                .transpose()
                .context("route weight")?,
            enabled: row.enabled,
        })
    }
}

impl TryFrom<&Model> for models::ActiveModel {
    type Error = ModelRepositoryError;

    fn try_from(model: &Model) -> Result<Self, Self::Error> {
        let identity = model
            .revision()
            .context("missing model revision identity")?;
        let organization =
            crate::to_bigint(model.organization_id()).context("organization identity")?;
        let resource_id = identity.resource_id.get();
        let value = model.configuration();
        let retry = &value.retry;
        Ok(Self {
            id: Set(crate::to_bigint(identity.row_id.get()).context("model revision identity")?),
            resource_id: Set(BigDecimal::from(resource_id)),
            namespace: Set(format!("org-{organization}")),
            resource_key: Set(format!("model-{resource_id}")),
            revision: Set(BigDecimal::from(identity.revision.get())),
            set_fields: Set(vec!["match.model".into()]),
            organization_id: Set(organization),
            name: Set(value.name.clone()),
            model_catalog_id: Set(value.catalog_id.map(BigDecimal::from)),
            price_book_id: Set(value.price_book_id.map(BigDecimal::from)),
            enabled: Set(value.enabled),
            selection_strategy: Set(value
                .selection_strategy
                .map(|v| models::SelectionStrategy::try_from_value(&v.as_str().to_owned()))
                .transpose()
                .context("selection strategy")?),
            required_capabilities: Set(Some(
                value
                    .required_capabilities
                    .iter()
                    .copied()
                    .map(|v: domain::Capability| Capability::try_from_value(&v.as_str().to_owned()))
                    .collect::<Result<_, _>>()
                    .context("required capabilities")?,
            )),
            retry_errors: Set(Some(
                retry
                    .errors
                    .iter()
                    .map(|v| models::RetryError::try_from_value(&v.as_str().to_owned()))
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
                .map(|v| models::RetryAfterResponseStarted::try_from_value(&v.as_str().to_owned()))
                .transpose()
                .context("stream retry policy")?),
            unknown_cost_policy: Set(value
                .unknown_cost_policy
                .map(|v| models::UnknownCostPolicy::try_from_value(&v.as_str().to_owned()))
                .transpose()
                .context("unknown cost policy")?),
            estimated_cost_policy: Set(value
                .estimated_cost_policy
                .map(|v| models::EstimatedCostPolicy::try_from_value(&v.as_str().to_owned()))
                .transpose()
                .context("estimated cost policy")?),
        })
    }
}

impl TryFrom<(i64, i64, i64, &ModelTarget)> for model_router::ActiveModel {
    type Error = ModelRepositoryError;

    fn try_from(
        (id, organization_id, model_id, target): (i64, i64, i64, &ModelTarget),
    ) -> Result<Self, Self::Error> {
        let membership_id =
            crate::to_bigint(target.installed_model_id).context("routing target identity")?;
        Ok(Self {
            id: Set(id),
            organization_id: Set(organization_id),
            model_id: Set(model_id),
            rule_id: Set(None),
            name: Set(target.name.clone()),
            model_catalog_id: Set(BigDecimal::from(target.model_catalog_id)),
            target_id: Set(membership_id),
            integrated_provider_id: Set(
                crate::to_bigint(target.provider_id).context("routing provider identity")?
            ),
            integrated_provider_model_id: Set(target.installed.then_some(membership_id)),
            priority: Set(target.priority),
            weight: Set(target
                .weight
                .map(|value| BigDecimal::from_str(&value.to_string()))
                .transpose()
                .context("route weight")?),
            enabled: Set(target.enabled),
        })
    }
}

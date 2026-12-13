use std::num::NonZeroU64;

use anyhow::Context;
use compallm_core::{
    facing_models::{FacingModel, FacingModelConfiguration, FacingModelRevision, FacingModelRule},
    persistent::facing_model::FacingModelRepositoryError,
};
use sea_orm::{ActiveEnum, Set};
use serde::de::DeserializeOwned;

use crate::{catalog::entities::rule, schema::facing_models};

fn decode<E: ActiveEnum<Value = String>, T: DeserializeOwned>(
    value: E,
) -> Result<T, anyhow::Error> {
    Ok(serde_json::from_value(value.to_value().into())?)
}

fn number(value: i64) -> Result<u64, anyhow::Error> {
    Ok(crate::from_bigint(value)?)
}

fn positive(value: u64) -> Result<NonZeroU64, anyhow::Error> {
    NonZeroU64::new(value).context("zero identity or revision")
}

pub(crate) struct StoredFacingModel(pub facing_models::Model, pub Vec<rule::Model>);

impl TryFrom<facing_models::Model> for FacingModel {
    type Error = FacingModelRepositoryError;

    fn try_from(row: facing_models::Model) -> Result<Self, Self::Error> {
        Self::try_from(StoredFacingModel(row, Vec::new()))
    }
}

impl TryFrom<StoredFacingModel> for FacingModel {
    type Error = FacingModelRepositoryError;

    fn try_from(StoredFacingModel(row, rules): StoredFacingModel) -> Result<Self, Self::Error> {
        let identity = FacingModelRevision {
            resource_id: positive(number(row.resource_id)?)?,
            row_id: positive(crate::from_bigint(row.id).context("model revision identity")?)?,
            revision: positive(number(row.revision)?)?,
        };
        let configuration = FacingModelConfiguration {
            name: row.name,
            enabled: row.enabled,
            catalog_id: row.model_catalog_id.map(number).transpose()?,
            price_book_id: row.price_book_id.map(number).transpose()?,
            unknown_cost_policy: row.unknown_cost_policy.map(decode).transpose()?,
            estimated_cost_policy: row.estimated_cost_policy.map(decode).transpose()?,
        };
        let router_id = positive(crate::from_bigint(row.router_id).context("router identity")?)?;
        let rules = rules
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;
        Ok(Self::from_revision(
            crate::from_bigint(row.organization_id).context("organization identity")?,
            identity,
            configuration,
        )
        .with_routing(router_id, rules))
    }
}

impl TryFrom<rule::Model> for FacingModelRule {
    type Error = FacingModelRepositoryError;

    fn try_from(row: rule::Model) -> Result<Self, Self::Error> {
        Ok(Self {
            name: row.name,
            condition: row.when_cel,
            priority: row.priority,
            changes: serde_json::from_value(row.then_changes)
                .context("stored facing model rule")?,
            price_book_id: row.then_price_book_id.map(number).transpose()?,
            router_id: row
                .router_id
                .map(|id| positive(crate::from_bigint(id).context("router identity")?))
                .transpose()?,
        })
    }
}

impl TryFrom<&FacingModel> for facing_models::ActiveModel {
    type Error = FacingModelRepositoryError;

    fn try_from(model: &FacingModel) -> Result<Self, Self::Error> {
        let identity = model
            .revision()
            .context("missing model revision identity")?;
        let organization =
            crate::to_bigint(model.organization_id()).context("organization identity")?;
        let router_id = model.router_id().context("missing router identity")?;
        let resource_id = identity.resource_id.get();
        let value = model.configuration();
        Ok(Self {
            id: Set(crate::to_bigint(identity.row_id.get()).context("model revision identity")?),
            router_id: Set(crate::to_bigint(router_id.get()).context("router identity")?),
            resource_id: Set(crate::to_bigint(resource_id).context("model identity")?),
            namespace: Set(format!("org-{organization}")),
            resource_key: Set(format!("model-{resource_id}")),
            revision: Set(crate::to_bigint(identity.revision.get()).context("model revision")?),
            set_fields: Set(vec!["match.model".into()]),
            organization_id: Set(organization),
            name: Set(value.name.clone()),
            model_catalog_id: Set(value
                .catalog_id
                .map(crate::to_bigint)
                .transpose()
                .context("model catalog identity")?),
            price_book_id: Set(value
                .price_book_id
                .map(crate::to_bigint)
                .transpose()
                .context("price book identity")?),
            enabled: Set(value.enabled),
            unknown_cost_policy: Set(value
                .unknown_cost_policy
                .map(|v| facing_models::UnknownCostPolicy::try_from_value(&v.as_str().to_owned()))
                .transpose()
                .context("unknown cost policy")?),
            estimated_cost_policy: Set(value
                .estimated_cost_policy
                .map(|v| facing_models::EstimatedCostPolicy::try_from_value(&v.as_str().to_owned()))
                .transpose()
                .context("estimated cost policy")?),
        })
    }
}

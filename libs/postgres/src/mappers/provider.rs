use anyhow::Context;
use compallm_core::{
    model::ModelCatalog,
    persistent::provider::ProviderRepositoryError,
    provider::{Provider, ProviderApiKey, ProviderModel},
};
use sea_orm::{Set, prelude::BigDecimal};

use crate::{
    catalog::entities::provider,
    schema::{integrated_provider_models, integrated_providers},
};

pub(crate) struct ProviderSnapshot {
    pub(crate) id: BigDecimal,
    pub(crate) resource_id: BigDecimal,
    pub(crate) revision: BigDecimal,
    pub(crate) origin: Option<BigDecimal>,
    pub(crate) namespace: String,
    pub(crate) resource_key: String,
}

impl TryFrom<(ProviderSnapshot, &Provider)> for provider::ActiveModel {
    type Error = ProviderRepositoryError;

    fn try_from((snapshot, value): (ProviderSnapshot, &Provider)) -> Result<Self, Self::Error> {
        let mut fields = vec!["connection".into(), "headers".into()];
        if value.config_url.is_some() {
            fields.push("config_url".into());
        }
        Ok(Self {
            id: Set(snapshot.id.into()),
            resource_id: Set(snapshot.resource_id),
            namespace: Set(snapshot.namespace),
            resource_key: Set(snapshot.resource_key),
            revision: Set(snapshot.revision),
            set_fields: Set(fields),
            use_id: Set(None),
            definition: Set(None),
            organization_id: Set(Some(
                crate::to_bigint(value.organization_id()).context("organization identity")?,
            )),
            user_id: Set(None),
            based_on_id: Set(snapshot.origin),
            name: Set(value.name.clone()),
            description: Set(value.description.clone()),
            logo_url: Set(value.logo_url.clone()),
            connection: Set(serde_json::to_value(&value.connection).context("provider connection")?),
            config_url: Set(value.config_url.clone()),
            headers: Set(serde_json::to_value(&value.headers).context("provider headers")?),
            authentication_options: Set(serde_json::to_value(
                value.connection.authentication.iter().collect::<Vec<_>>(),
            )
            .context("provider authentication options")?),
            source_id: Set(None),
        })
    }
}

pub(crate) struct InstalledProvider(pub integrated_providers::Model, pub provider::Model);

impl TryFrom<InstalledProvider> for Provider {
    type Error = ProviderRepositoryError;

    fn try_from(
        InstalledProvider(installed, config): InstalledProvider,
    ) -> Result<Self, Self::Error> {
        let id = std::num::NonZeroU64::new(
            crate::from_bigint(installed.id).context("installed provider identity")?,
        )
        .context("zero installed provider identity")?;
        let organization =
            crate::from_bigint(installed.organization_id).context("organization identity")?;
        let connection =
            serde_json::from_value(config.connection).context("stored provider connection")?;
        let credential = installed
            .credentials
            .context("missing provider credential")?;
        let credential =
            ProviderApiKey::try_from(credential).context("stored provider credential")?;
        let mut result =
            Self::new(organization, installed.name, connection, credential).with_id(id);
        let origin = config
            .based_on_id
            .map(|id| id.to_plain_string().parse())
            .transpose()
            .context("provider origin identity")?;
        result.set_catalog_origin(origin);
        result.description = config.description;
        result.logo_url = config.logo_url;
        result.config_url = config.config_url;
        result.headers =
            serde_json::from_value(config.headers).context("stored provider headers")?;
        Ok(result)
    }
}

pub(crate) struct InstalledModel<'a>(
    pub &'a integrated_provider_models::Model,
    pub &'a Provider,
    pub &'a ModelCatalog,
);

impl TryFrom<InstalledModel<'_>> for ProviderModel {
    type Error = ProviderRepositoryError;

    fn try_from(
        InstalledModel(installed, provider, config): InstalledModel<'_>,
    ) -> Result<Self, Self::Error> {
        let mut protocols = config.connections.keys().copied();
        let protocol = protocols
            .next()
            .context("installed model requires a configured protocol")?;
        if protocols.next().is_some() {
            return Err(
                anyhow::anyhow!("installed model has multiple configured protocols").into(),
            );
        }
        let id = std::num::NonZeroU64::new(
            crate::from_bigint(installed.id).context("installed model identity")?,
        )
        .context("zero installed model identity")?;
        Ok(Self::try_from((config, protocol))
            .context("stored model configuration")?
            .with_installation(id, provider))
    }
}

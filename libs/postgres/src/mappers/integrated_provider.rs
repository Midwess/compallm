use anyhow::Context;
use compallm_core::{
    catalog::{ModelCatalog, ProviderCatalog, configuration::Authentication},
    integrated::{IntegratedModel, IntegratedProvider, ProviderApiKey},
    persistent::integrated_provider::IntegratedProviderRepositoryError,
};
use sea_orm::Set;

use crate::{
    catalog::entities::provider,
    schema::{integrated_models, integrated_providers},
};

pub(crate) struct ProviderSnapshot {
    pub(crate) id: i64,
    pub(crate) resource_id: i64,
    pub(crate) revision: i64,
    pub(crate) origin: Option<i64>,
    pub(crate) namespace: String,
    pub(crate) resource_key: String,
}

impl TryFrom<(ProviderSnapshot, &IntegratedProvider)> for provider::ActiveModel {
    type Error = IntegratedProviderRepositoryError;

    fn try_from(
        (snapshot, value): (ProviderSnapshot, &IntegratedProvider),
    ) -> Result<Self, Self::Error> {
        let catalog = value.catalog();
        let mut connection =
            serde_json::to_value(&catalog.connection).context("provider connection")?;
        if let Some(protocol) = catalog.connection_protocol {
            connection["protocol"] = serde_json::to_value(protocol).context("provider protocol")?;
        }
        if !catalog.connection_parameters.is_empty() {
            connection["parameters"] = serde_json::to_value(&catalog.connection_parameters)
                .context("provider connection parameters")?;
        }
        let mut fields = vec!["connection".into(), "headers".into()];
        if catalog.config_url.is_some() {
            fields.push("config_url".into());
        }
        Ok(Self {
            id: Set(snapshot.id),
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
            name: Set(value.catalog().name.clone()),
            description: Set(value.catalog().description.clone()),
            logo_url: Set(value.catalog().logo_url.clone()),
            connection: Set(connection),
            config_url: Set(value.catalog().config_url.clone()),
            headers: Set(
                serde_json::to_value(&value.catalog().headers).context("provider headers")?
            ),
            authentication_options: Set(serde_json::to_value(
                value
                    .catalog()
                    .connection
                    .authentication
                    .iter()
                    .collect::<Vec<_>>(),
            )
            .context("provider authentication options")?),
            source_id: Set(None),
        })
    }
}

pub(crate) struct InstalledProvider(pub integrated_providers::Model, pub provider::Model);

impl TryFrom<InstalledProvider> for IntegratedProvider {
    type Error = IntegratedProviderRepositoryError;

    fn try_from(
        InstalledProvider(installed, config): InstalledProvider,
    ) -> Result<Self, Self::Error> {
        let id = std::num::NonZeroU64::new(
            crate::from_bigint(installed.id).context("installed provider identity")?,
        )
        .context("zero installed provider identity")?;
        let organization =
            crate::from_bigint(installed.organization_id).context("organization identity")?;
        let origin = config
            .based_on_id
            .as_ref()
            .copied()
            .map(crate::from_bigint)
            .transpose()
            .context("provider origin identity")?;
        let catalog = ProviderCatalog::try_from(config).context("stored provider catalog")?;
        let credential = installed
            .credentials
            .map(ProviderApiKey::try_from)
            .transpose()
            .context("stored provider credential")?;
        if credential.is_none() && catalog.connection.authentication != Some(Authentication::None) {
            return Err(anyhow::anyhow!("missing provider credential").into());
        }
        let mut result =
            Self::from_catalog(organization, installed.name, catalog, credential).with_id(id);
        result.set_catalog_origin(origin);
        Ok(result)
    }
}

pub(crate) struct InstalledModel<'a>(
    pub &'a integrated_models::Model,
    pub &'a IntegratedProvider,
    pub ModelCatalog,
);

impl TryFrom<InstalledModel<'_>> for IntegratedModel {
    type Error = IntegratedProviderRepositoryError;

    fn try_from(
        InstalledModel(installed, provider, mut catalog): InstalledModel<'_>,
    ) -> Result<Self, Self::Error> {
        catalog
            .selected_connection()
            .context("installed model requires exactly one configured protocol")?;
        for connection in catalog.connections.values_mut() {
            connection
                .base_url
                .clone_from(&provider.catalog().connection.base_url);
        }
        let id = std::num::NonZeroU64::new(
            crate::from_bigint(installed.id).context("installed model identity")?,
        )
        .context("zero installed model identity")?;
        let mut model = Self::from_catalog(catalog).with_installation(id, provider);
        model.set_enabled(installed.enabled);
        Ok(model)
    }
}

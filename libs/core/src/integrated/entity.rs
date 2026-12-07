use std::{num::NonZeroU64, sync::LazyLock};

use cedar_policy::SchemaFragment;
use hero::distributed_id::{generator::DistributedIdError, try_gen_id};

use crate::{
    authorization::{
        SystemPolicy,
        policy::{EntityType, Policy},
    },
    catalog::{
        ModelCatalog, ProviderCatalog,
        configuration::{Connection, Protocol, ServiceKind},
    },
};

use super::ProviderApiKey;

#[derive(Clone, Debug, PartialEq)]
pub struct IntegratedProvider {
    id: u64,
    organization_id: u64,
    pub name: String,
    catalog: ProviderCatalog,
    catalog_origin_id: Option<u64>,
    credential: Option<ProviderApiKey>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IntegratedModel {
    id: u64,
    organization_id: u64,
    provider_id: u64,
    catalog: ModelCatalog,
    enabled: bool,
}

impl IntegratedProvider {
    pub fn new(
        organization_id: u64,
        name: String,
        connection: Connection,
        credential: ProviderApiKey,
    ) -> Self {
        let catalog = ProviderCatalog::custom(name.clone(), connection);
        Self::from_catalog(organization_id, name, catalog, Some(credential))
    }

    pub fn from_catalog(
        organization_id: u64,
        name: String,
        catalog: ProviderCatalog,
        credential: Option<ProviderApiKey>,
    ) -> Self {
        Self {
            id: 0,
            organization_id,
            name,
            catalog,
            catalog_origin_id: None,
            credential,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn organization_id(&self) -> u64 {
        self.organization_id
    }
    pub fn catalog(&self) -> &ProviderCatalog {
        &self.catalog
    }
    pub fn catalog_mut(&mut self) -> &mut ProviderCatalog {
        &mut self.catalog
    }
    pub fn credential(&self) -> Option<&ProviderApiKey> {
        self.credential.as_ref()
    }
    pub fn replace_credential(&mut self, credential: ProviderApiKey) {
        self.credential = Some(credential);
    }
    pub fn with_id(mut self, id: NonZeroU64) -> Self {
        self.id = id.get();
        self
    }
    pub fn catalog_origin_id(&self) -> Option<u64> {
        self.catalog_origin_id
    }
    pub fn set_catalog_origin(&mut self, id: Option<u64>) {
        self.catalog_origin_id = id;
    }

    pub async fn initialize_id(&mut self) -> Result<(), DistributedIdError> {
        self.id = try_gen_id().await?;
        Ok(())
    }
}

impl IntegratedModel {
    pub fn new(
        name: String,
        service_kind: ServiceKind,
        protocol: Protocol,
        connection: Connection,
    ) -> Self {
        Self::from_catalog(ModelCatalog::custom(
            name,
            service_kind,
            protocol,
            connection,
        ))
    }

    pub fn from_catalog(catalog: ModelCatalog) -> Self {
        Self {
            id: 0,
            organization_id: 0,
            provider_id: 0,
            catalog,
            enabled: true,
        }
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn organization_id(&self) -> u64 {
        self.organization_id
    }
    pub fn provider_id(&self) -> u64 {
        self.provider_id
    }
    pub fn catalog(&self) -> &ModelCatalog {
        &self.catalog
    }
    pub fn catalog_mut(&mut self) -> &mut ModelCatalog {
        &mut self.catalog
    }
    pub fn with_installation(mut self, id: NonZeroU64, provider: &IntegratedProvider) -> Self {
        self.id = id.get();
        self.organization_id = provider.organization_id();
        self.provider_id = provider.id();
        self
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub async fn initialize_id(
        &mut self,
        provider: &IntegratedProvider,
    ) -> Result<(), DistributedIdError> {
        self.id = try_gen_id().await?;
        self.organization_id = provider.organization_id();
        self.provider_id = provider.id();
        Ok(())
    }
}

impl TryFrom<(&ModelCatalog, Protocol)> for IntegratedModel {
    type Error = validify::ValidationErrors;

    fn try_from((template, protocol): (&ModelCatalog, Protocol)) -> Result<Self, Self::Error> {
        let connection = template
            .connections
            .get(&protocol)
            .ok_or_else(|| super::validation::invalid("unsupported_model_operation"))?;
        if template.service_kind.is_none() {
            return Err(super::validation::invalid("invalid_model"));
        }
        let mut catalog = template.clone();
        catalog.connections = [(protocol, connection.clone())].into();
        if catalog.service_kind == Some(ServiceKind::Llm) {
            catalog.operation_kinds = vec![match protocol {
                Protocol::OpenaiResponses => crate::catalog::Operation::Responses,
                _ => crate::catalog::Operation::Chat,
            }];
        }
        Ok(Self::from_catalog(catalog))
    }
}

impl SystemPolicy for IntegratedProvider {
    /// Declares connection management without exposing provider secrets.
    ///
    /// - `provider.read`: list providers and read their non-secret configuration;
    ///   omit API keys and stored secret-header values from every response.
    /// - `provider.create`: create a connection in the destination Organization; creation
    ///   neither performs inference nor requires a successful connection test.
    ///   This targets the container, not a nonexistent Provider; admission, timeout,
    ///   upstream billing, and network-safety contracts remain required before shipping.
    /// - `provider.configuration.update`: change permitted non-secret connection configuration.
    /// - `provider.credential.replace`: replace a key without revealing its predecessor;
    ///   generic update does not imply this action, and no credential-read action exists.
    /// - `provider.delete`: delete the connection through scoped retention/route cleanup.
    ///
    /// A full configuration replacement that changes models, prices, or credentials
    /// must check their additional actions. Concrete targets, organization isolation,
    /// safe field projection, and deletion dependencies are service responsibilities.
    fn policy() -> SchemaFragment {
        static DEFINITION: LazyLock<SchemaFragment> =
            LazyLock::new(|| Policy::new(EntityType::IntegratedProvider).into());
        DEFINITION.clone()
    }
}

impl SystemPolicy for IntegratedModel {
    /// Declares configured upstream models, distinct from logical Model resources.
    ///
    /// - `provider.model.read`: list configured models and inspect their non-secret configuration,
    ///   including configured costs; no API keys or secret header values are returned.
    /// - `provider.model.create`: configure an upstream model beneath that Provider;
    ///   it grants neither logical-model creation nor inference invocation.
    /// - `provider.model.configuration.update`: edit permitted routing/protocol/availability settings;
    ///   pricing and credential replacement require additional permissions.
    /// - `provider.model.pricing.update`: change upstream costs for this ProviderModel,
    ///   separate from organization-facing logical-model pricing.
    /// - `provider.model.delete`: remove this configuration with scoped binding cleanup;
    ///   logical models and usage retention follow their own deletion contracts.
    ///
    /// The provider and model must share their actual organization. A typed provider
    /// reference alone does not prove that consistency. Reads/updates can target disabled
    /// models; this fragment supplies no grants or inference permission.
    fn policy() -> SchemaFragment {
        static DEFINITION: LazyLock<SchemaFragment> =
            LazyLock::new(|| Policy::new(EntityType::IntegratedModel).into());
        DEFINITION.clone()
    }
}

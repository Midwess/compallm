use compallm_core::catalog::{ModelCatalog, ProviderCatalog};
use compallm_core::integrated::{IntegratedModel as CoreModel, IntegratedProvider as CoreProvider};
use juniper::{ID, graphql_object};

pub struct IntegratedProvider(pub(super) CoreProvider);

impl From<CoreProvider> for IntegratedProvider {
    fn from(provider: CoreProvider) -> Self {
        Self(provider)
    }
}

pub struct IntegratedModel(pub(super) CoreModel);

#[graphql_object(context=crate::graphql::GraphqlContext)]
impl IntegratedProvider {
    async fn provider_catalog_id(
        &self,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Option<ID>, crate::graphql::error::Error> {
        let Some(origin) = self.0.catalog_origin_id() else {
            return Ok(None);
        };
        Ok(repository
            .provider_key(origin)
            .await
            .map_err(|_| crate::graphql::error::Error::internal())?
            .map(ID::new))
    }
    fn catalog(&self) -> IntegratedProviderCatalog<'_> {
        IntegratedProviderCatalog(self.0.catalog())
    }

    async fn models(
        &self,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
        #[graphql(context)] authority: &crate::http::authorization::AuthorizationContext,
    ) -> Result<Vec<IntegratedModel>, crate::graphql::error::Error> {
        use compallm_core::authorization::{condition::CheckPermission, policy::Action};
        let permission = authority.member_permission().await?;
        Action::IntegratedModelRead
            .check_permission(&permission)
            .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
        Ok(repository
            .models(&self.0)
            .await
            .map_err(|_| crate::graphql::error::Error::internal())?
            .into_iter()
            .map(IntegratedModel)
            .collect())
    }

    fn id(&self) -> ID {
        ID::new(self.0.id().to_string())
    }
    fn organization_id(&self) -> ID {
        ID::new(self.0.organization_id().to_string())
    }
    fn name(&self) -> &str {
        &self.0.name
    }
}

#[graphql_object(context=crate::graphql::GraphqlContext)]
impl IntegratedModel {
    fn enabled(&self) -> bool {
        self.0.enabled()
    }
    fn catalog(&self) -> IntegratedModelCatalog<'_> {
        IntegratedModelCatalog(self.0.catalog())
    }
    fn id(&self) -> ID {
        ID::new(self.0.id().to_string())
    }
    fn integrated_provider_id(&self) -> ID {
        ID::new(self.0.provider_id().to_string())
    }
}

pub struct IntegratedProviderCatalog<'a>(&'a ProviderCatalog);

#[graphql_object(context=crate::graphql::GraphqlContext)]
impl IntegratedProviderCatalog<'_> {
    fn name(&self) -> &str {
        &self.0.name
    }

    fn header_names(&self) -> Vec<&str> {
        self.0.headers.keys().map(String::as_str).collect()
    }
    fn base_url(&self) -> Option<&str> {
        self.0.connection.base_url.as_deref()
    }
    fn logo_url(&self) -> Option<&str> {
        self.0.logo_url.as_deref()
    }
    fn description(&self) -> Option<&str> {
        self.0.description.as_deref()
    }
}

pub struct IntegratedModelCatalog<'a>(&'a ModelCatalog);

#[graphql_object(context=crate::graphql::GraphqlContext)]
impl IntegratedModelCatalog<'_> {
    fn catalog_key(&self) -> &str {
        &self.0.id
    }
    fn header_names(&self) -> Vec<&str> {
        self.0.headers.keys().map(String::as_str).collect()
    }

    fn body_defaults(&self) -> Vec<super::configuration::ConfigurationEntry> {
        self.0
            .body_defaults
            .iter()
            .map(|(key, value)| super::configuration::ConfigurationEntry {
                key: key.clone(),
                value: value.to_string(),
            })
            .collect()
    }
    fn name(&self) -> &str {
        &self.0.name
    }
    fn protocol(&self) -> Option<super::configuration::UpstreamProtocol> {
        self.0
            .selected_connection()
            .map(|(protocol, _)| protocol.into())
    }
    fn path(&self) -> Option<&str> {
        self.0
            .selected_connection()
            .and_then(|(_, connection)| connection.path.as_deref())
    }
    fn text(&self) -> super::capability::TextCapabilities {
        (&self.0.text).into()
    }
    fn context_tokens(&self) -> Option<super::scalar::ContextTokens> {
        self.0
            .limits
            .context_tokens
            .and_then(|value| value.try_into().ok())
    }
    fn capabilities(&self) -> Vec<super::input::ProviderModelCapability> {
        self.0
            .supported_capabilities()
            .into_iter()
            .map(Into::into)
            .collect()
    }
    fn input_price(&self) -> Option<String> {
        super::pricing::TokenDefaults::from(&self.0.text).input
    }
    fn output_price(&self) -> Option<String> {
        super::pricing::TokenDefaults::from(&self.0.text).output
    }
    fn cached_price(&self) -> Option<String> {
        super::pricing::TokenDefaults::from(&self.0.text).cached
    }
}

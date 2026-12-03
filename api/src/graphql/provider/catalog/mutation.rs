use super::{ModelCatalog, input::*};
use crate::{
    graphql::{base_type::Payload, error::Error},
    http::authorization::AuthorizationContext,
};
use compallm_core::{model::ModelCatalog as Domain, provider::*};
use compallm_postgres::catalog::repository::{CatalogRepository, CatalogScope};
use juniper::ID;
use validify::Validify;

impl ModelCatalogPriceInput {
    fn amount(self) -> Result<Option<rust_decimal::Decimal>, Error> {
        if !self.enabled {
            return Ok(None);
        }
        let value = self
            .value
            .ok_or_else(|| Error::message("Enter a custom price."))?;
        value
            .parse()
            .map(Some)
            .map_err(|_| Error::message("Enter a valid custom price."))
    }
}

impl ModelCatalogCustomizeInput {
    fn apply_to(self, model: &mut Domain, default: Option<&Domain>) -> Result<Vec<String>, Error> {
        let input_price = self
            .input_price
            .map(ModelCatalogPriceInput::amount)
            .transpose()?;
        let output_price = self
            .output_price
            .map(ModelCatalogPriceInput::amount)
            .transpose()?;
        let cached_price = self
            .cached_price
            .map(ModelCatalogPriceInput::amount)
            .transpose()?;
        let body_defaults = self
            .body_defaults
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| {
                        let value = serde_json::from_str(&entry.value)
                            .map_err(|_| Error::message("Enter a valid JSON value."))?;
                        Ok((entry.key, value))
                    })
                    .collect::<Result<BodyDefaults, Error>>()
            })
            .transpose()?;

        let mut changed = Vec::new();
        if let Some(name) = self.name {
            model.name = name;
            changed.push("name".into());
        }
        if self.protocol.is_some() {
            changed.push("protocol".into());
        }
        if let Some(path) = self.path {
            model.set_endpoint_path(self.protocol.map(Into::into), path)?;
            changed.push("path".into());
        }
        if let Some(limits) = self.limits {
            model.set_token_limits(
                limits.context.map(|value| value.get()),
                limits.input.map(|value| value.get()),
                limits.output.map(|value| value.get()),
                default,
            );
            changed.push("limits".into());
        }
        if let Some(price) = input_price {
            model.set_input_price(price, default);
            changed.push("input_price".into());
        }
        if let Some(price) = output_price {
            model.set_output_price(price, default);
            changed.push("output_price".into());
        }
        if let Some(price) = cached_price {
            model.set_cached_price(price, default)?;
            changed.push("cached_price".into());
        }
        if let Some(capabilities) = self.capabilities {
            let capabilities = capabilities.into_iter().map(Into::into).collect::<Vec<_>>();
            model.set_capabilities(&capabilities)?;
            changed.push("capabilities".into());
        }
        if let Some(effort) = self.effort_mapping {
            let mapping = [
                (EffortLevel::Low, effort.low),
                (EffortLevel::Medium, effort.medium),
                (EffortLevel::High, effort.high),
                (EffortLevel::Xhigh, effort.xhigh),
                (EffortLevel::Max, effort.max),
            ]
            .into_iter()
            .filter_map(|(key, value)| value.map(|value| (key, value)))
            .collect();
            model.set_effort_mapping(mapping)?;
            changed.push("effort_mapping".into());
        }
        if let Some(headers) = self.headers {
            model.headers = headers
                .into_iter()
                .map(|entry| (entry.key, entry.value))
                .collect();
            changed.push("headers".into());
        }
        if let Some(body_defaults) = body_defaults {
            model.body_defaults = body_defaults;
            changed.push("body_defaults".into());
        }
        model.validate_configuration()?;
        Ok(changed)
    }
}

pub async fn customize(
    provider: ID,
    id: ID,
    mut input: ModelCatalogCustomizeInput,
    authority: &AuthorizationContext,
    repository: &CatalogRepository,
) -> Result<Payload<ModelCatalog>, Error> {
    input.validify()?;
    let permission = authority.member_permission().await?;
    let scope = CatalogScope {
        organization_id: permission.organization_id(),
        user_id: permission.user_id(),
    };
    let personal = repository
        .personal_row(&provider, &id, scope)
        .await
        .map_err(|_| Error::internal())?;
    let global = repository
        .global_row(&provider, &id)
        .await
        .map_err(|_| Error::internal())?;
    let base = global.as_ref().map(|v| v.row_id);
    let default = global.clone().map(Domain::from);
    let row = personal
        .or(global)
        .ok_or_else(|| Error::message("This catalog model is unavailable."))?;
    let mut model = Domain::from(row);
    let changed = input.apply_to(&mut model, default.as_ref())?;
    let result = repository
        .save_personal(model, scope, base, &changed)
        .await
        .map_err(|_| Error::internal())?;
    Ok(ModelCatalog(result).into())
}
pub async fn create(
    provider: ID,
    mut input: ModelCatalogCreateInput,
    authority: &AuthorizationContext,
    repository: &CatalogRepository,
) -> Result<Payload<ModelCatalog>, Error> {
    input.validify()?;
    let input = input.configuration;
    let permission = authority.member_permission().await?;
    let scope = CatalogScope {
        organization_id: permission.organization_id(),
        user_id: permission.user_id(),
    };
    let parent = repository
        .provider(&provider)
        .await
        .map_err(|_| Error::internal())?
        .ok_or_else(|| Error::message("This catalog provider is unavailable."))?;
    let protocol = input
        .protocol
        .ok_or_else(|| Error::message("Choose a text operation."))?;
    let protocol: Protocol = protocol.into();
    let mut connection = parent.connection;
    if !matches!(connection.authentication, Some(Authentication::ApiKey(_))) {
        connection.authentication = parent
            .authentication_options
            .into_iter()
            .find(|v| matches!(v, Authentication::ApiKey(_)));
    }
    let mut model = Domain {
        id: format!("custom:{}", uuid::Uuid::new_v4()),
        revision_id: None,
        custom_fields: Default::default(),
        research_id: None,
        provider_catalog_id: provider.to_string(),
        name: String::new(),
        display_name: None,
        description: None,
        service_kind: Some(ServiceKind::Llm),
        connections: [(protocol, connection)].into(),
        headers: Default::default(),
        body_defaults: Default::default(),
        text: TextCapabilities {
            input: CapabilitySupport::supported(TextInput::default(), None),
            output: CapabilitySupport::supported(TextGeneration::default(), None),
        },
        vision: Default::default(),
        pdf: Default::default(),
        audio: Default::default(),
        video: Default::default(),
        image_generation: Default::default(),
        tools: Default::default(),
        structured_output: Default::default(),
        search: Default::default(),
        limits: Default::default(),
        billing: None,
        route_selection: None,
    };
    let changed = input.apply_to(&mut model, None)?;
    if model.name.is_empty()
        || model
            .connections
            .get(&protocol)
            .and_then(|v| v.path.as_ref())
            .is_none()
    {
        return Err(Error::message(
            "Enter a model identifier and endpoint path.",
        ));
    }
    if !matches!(
        model
            .connections
            .get(&protocol)
            .and_then(|v| v.authentication.as_ref()),
        Some(Authentication::ApiKey(_))
    ) {
        return Err(Error::message(
            "Choose an API-key provider for this text model.",
        ));
    }
    Ok(ModelCatalog(
        repository
            .save_personal(model, scope, None, &changed)
            .await
            .map_err(|_| Error::internal())?,
    )
    .into())
}
pub async fn reset(
    provider: ID,
    id: ID,
    authority: &AuthorizationContext,
    repository: &CatalogRepository,
) -> Result<Payload<ModelCatalog>, Error> {
    let permission = authority.member_permission().await?;
    let scope = CatalogScope {
        organization_id: permission.organization_id(),
        user_id: permission.user_id(),
    };
    let global = repository
        .global_row(&provider, &id)
        .await
        .map_err(|_| Error::internal())?
        .ok_or_else(|| Error::message("Custom models must be deleted instead of reset."))?;
    repository
        .delete_personal(&provider, &id, scope, false)
        .await
        .map_err(|_| Error::internal())?;
    Ok(ModelCatalog(Domain::from(global)).into())
}
pub async fn delete(
    provider: ID,
    id: ID,
    authority: &AuthorizationContext,
    repository: &CatalogRepository,
) -> Result<Payload<bool>, Error> {
    let permission = authority.member_permission().await?;
    let scope = CatalogScope {
        organization_id: permission.organization_id(),
        user_id: permission.user_id(),
    };
    Ok(repository
        .delete_personal(&provider, &id, scope, true)
        .await
        .map_err(|_| Error::internal())?
        .into())
}

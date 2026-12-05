use super::{IntegratedProvider, input::ProviderCreateFromCatalogInput};
use crate::{
    graphql::{base_type::Payload, error::Error},
    http::authorization::AuthorizationContext,
};
use compallm_core::{
    authorization::{condition::CheckPermission, policy::Action},
    catalog::configuration::*,
    integrated::{
        CreationService, IntegratedModel, IntegratedProvider as CoreProvider, ProviderApiKey,
        ProviderCreationError, ProviderCredentialCipher,
    },
};
use compallm_postgres::catalog::repository::{CatalogRepository, CatalogScope};
use validify::{Validate, Validify};

pub async fn remove_model(
    provider_id: juniper::ID,
    model_id: juniper::ID,
    authority: &AuthorizationContext,
    repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
    routers: &compallm_postgres::repository::router::RouterRepository,
) -> Result<Payload<bool>, Error> {
    use compallm_core::{
        authorization::{condition::ForAction, error::AuthorizationError},
        persistent::integrated_provider::IntegratedProviderRepositoryError,
    };
    let permission = authority.member_permission().await?;
    for action in [Action::IntegratedProviderRead, Action::IntegratedModelRead] {
        action
            .check_permission(&permission)
            .map_err(AuthorizationError::from)?;
    }
    let provider_id = provider_id.parse().map_err(|_| Error::invalid_input())?;
    let model_id = model_id.parse().map_err(|_| Error::invalid_input())?;
    let Some(provider) = repository
        .find_by_id(provider_id)
        .await
        .map_err(|_| Error::internal())?
    else {
        return Ok(false.into());
    };
    let Some(model) = repository
        .model(&provider, model_id)
        .await
        .map_err(|_| Error::internal())?
    else {
        return Ok(false.into());
    };
    model
        .for_action(Action::IntegratedModelDelete)
        .check_permission(&permission)
        .map_err(AuthorizationError::from)?;
    match repository.remove_model(provider_id, model_id).await {
        Ok(removed) => Ok(removed.into()),
        Err(IntegratedProviderRepositoryError::RoutesInUse) => {
            let models = if Action::FacingModelRead
                .check_permission(&permission)
                .is_ok()
            {
                routers
                    .facing_models_using(permission.organization_id(), model_id)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Err(Error::integrated_model_in_use(&models))
        }
        Err(_) => Err(Error::internal()),
    }
}

pub async fn create(
    mut input: ProviderCreateFromCatalogInput,
    authority: &AuthorizationContext,
    catalog: &CatalogRepository,
    service: &CreationService<'_>,
    cipher: &Option<ProviderCredentialCipher>,
    storage: &Option<std::sync::Arc<compallm_storage::S3Storage>>,
) -> Result<Payload<IntegratedProvider>, Error> {
    input.validify()?;
    let permission = authority.member_permission().await?;
    for action in [
        Action::IntegratedProviderCreate,
        Action::IntegratedProviderRead,
    ] {
        action
            .check_permission(&permission)
            .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    }
    let template = catalog
        .provider(&input.provider_catalog_id)
        .await
        .map_err(|_| Error::internal())?
        .ok_or_else(|| Error::message("This catalog provider is unavailable."))?;
    let mut connection = template.connection.clone();
    if !matches!(connection.authentication, Some(Authentication::ApiKey(_))) {
        connection.authentication = template
            .authentication_options
            .iter()
            .find(|v| matches!(v, Authentication::ApiKey(_)))
            .cloned();
    }
    if !matches!(connection.authentication, Some(Authentication::ApiKey(_))) {
        return Err(Error::message(
            "This provider does not support API-key creation yet.",
        ));
    }
    connection.base_url = Some(input.base_url);
    connection
        .timeout_ms
        .get_or_insert(DEFAULT_REQUEST_TIMEOUT_MS);
    if connection.endpoint.required_inputs.is_empty() {
        connection.endpoint.mode = EndpointMode::Fixed;
    }
    connection.validate()?;
    let scope = CatalogScope {
        organization_id: permission.organization_id(),
        user_id: permission.user_id(),
    };
    let mut models = Vec::with_capacity(input.models.len());
    for selected in input.models {
        let template = catalog
            .model(&input.provider_catalog_id, &selected.id, Some(scope))
            .await
            .map_err(|_| Error::internal())?
            .ok_or_else(|| {
                Error::message("An enabled model is unavailable. Reload its saved configuration.")
            })?;
        let protocol = selected.protocol.into();
        let mut model = IntegratedModel::try_from((&template, protocol))?;
        let model_connection = model
            .catalog_mut()
            .connections
            .get_mut(&protocol)
            .ok_or_else(Error::internal)?;
        model_connection.base_url = connection.base_url.clone();
        model_connection
            .timeout_ms
            .get_or_insert(DEFAULT_REQUEST_TIMEOUT_MS);
        if model_connection.authentication.is_none() {
            model_connection.authentication = connection.authentication.clone();
        }
        model_connection.endpoint = connection.endpoint.clone();
        model.validate()?;
        models.push(model);
    }
    let logo_url = if let Some(id) = input.logo_upload_id {
        let storage = storage
            .as_ref()
            .ok_or_else(|| Error::message("Image uploads are unavailable."))?;
        Some(
            storage
                .provider_logo_uploaded(
                    permission.organization_id(),
                    permission.user_id(),
                    uuid::Uuid::parse_str(&id).map_err(|_| Error::invalid_input())?,
                )
                .await
                .map_err(|_| Error::message("Upload the logo before creating the provider."))?,
        )
    } else {
        match input.logo_url {
            Some(value) if template.logo_url.as_ref() == Some(&value) => Some(value),
            Some(_) => {
                return Err(Error::message(
                    "Choose the provider logo or a verified uploaded image.",
                ));
            }
            None => template.logo_url,
        }
    };
    let key = ProviderApiKey::new(
        &input.api_key,
        cipher.as_ref().ok_or_else(|| {
            Error::message(
                "Provider creation is unavailable until credential encryption is configured.",
            )
        })?,
    )
    .map_err(|_| Error::message("The API key could not be protected."))?;
    let mut provider = CoreProvider::new(permission.organization_id(), input.name, connection, key);
    provider.catalog_mut().description = template.description;
    provider.catalog_mut().logo_url = logo_url;
    provider.catalog_mut().connection_protocol = template.connection_protocol;
    provider.catalog_mut().connection_parameters = template.connection_parameters;
    provider.set_catalog_origin(Some(template.revision_id));
    if provider
        .catalog()
        .connection
        .base_url
        .as_deref()
        .map(|url| url.trim_end_matches('/'))
        == template
            .connection
            .base_url
            .as_deref()
            .map(|url| url.trim_end_matches('/'))
    {
        provider.catalog_mut().config_url = template.config_url;
    }
    provider.catalog_mut().headers = input
        .headers
        .into_iter()
        .map(|v| (v.key, v.value))
        .collect();
    let created = service
        .create(&permission, provider, models)
        .await
        .map_err(|error| match error {
            ProviderCreationError::NameAlreadyExists => {
                Error::message("A provider with this name already exists.")
            }
            ProviderCreationError::InvalidInput(v) => v.into(),
            ProviderCreationError::Permission(v) => {
                compallm_core::authorization::error::AuthorizationError::from(v).into()
            }
            _ => Error::internal(),
        })?;
    Ok(IntegratedProvider::from(created).into())
}

pub async fn logo(
    mut input: crate::graphql::user::input::ImageUploadInput,
    authority: &AuthorizationContext,
    storage: &Option<std::sync::Arc<compallm_storage::S3Storage>>,
) -> Result<Payload<ProviderLogoUpload>, Error> {
    input.validify()?;
    let p = authority.member_permission().await?;
    Action::IntegratedProviderCreate
        .check_permission(&p)
        .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    let constraints = compallm_core::persistent::storage::AvatarUploadConstraints::image(
        input.media_type.into(),
        input.size as u64,
    )
    .map_err(|_| Error::invalid_input())?;
    let id = uuid::Uuid::new_v4();
    let upload = storage
        .as_ref()
        .ok_or_else(|| Error::message("Image uploads are unavailable."))?
        .generate_provider_logo(p.organization_id(), p.user_id(), id, &constraints)
        .await
        .map_err(|_| Error::message("The logo upload could not be prepared."))?;
    Ok(ProviderLogoUpload {
        id: id.to_string(),
        upload: upload.into(),
    }
    .into())
}
#[derive(juniper::GraphQLObject)]
#[graphql(context=crate::graphql::GraphqlContext)]
pub struct ProviderLogoUpload {
    pub id: String,
    pub upload: crate::graphql::user::AvatarUpload,
}

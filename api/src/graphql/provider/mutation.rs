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

use compallm_core::{
    authorization::condition::ForAction,
    persistent::integrated_provider::{
        IntegratedProviderRepository as _, IntegratedProviderRepositoryError,
    },
};
use compallm_postgres::repository::{
    integrated_provider::IntegratedProviderRepository, router::RouterRepository,
};
use juniper::ID;

fn management_error(error: IntegratedProviderRepositoryError) -> Error {
    match error {
        IntegratedProviderRepositoryError::NotFound => {
            Error::message("Integration or model is unavailable.")
        }
        IntegratedProviderRepositoryError::NameAlreadyExists => {
            Error::message("An integration with this name already exists.")
        }
        IntegratedProviderRepositoryError::Stale => {
            Error::message("The model changed. Reload it before saving again.")
        }
        _ => Error::internal(),
    }
}

pub async fn update(
    id: ID,
    mut input: super::input::ProviderPatchInput,
    authority: &AuthorizationContext,
    repository: &IntegratedProviderRepository,
) -> Result<Payload<IntegratedProvider>, Error> {
    input.validify()?;
    if input.api_key.is_some() || input.models.is_some() {
        return Err(Error::invalid_input());
    }
    let permission = authority.member_permission().await?;
    Action::IntegratedProviderRead
        .check_permission(&permission)
        .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    let id = id.parse().map_err(|_| Error::invalid_input())?;
    let provider = repository
        .find_by_id(id)
        .await
        .map_err(management_error)?
        .ok_or_else(|| Error::message("Integration is unavailable."))?;
    provider
        .for_action(Action::IntegratedProviderConfigurationUpdate)
        .check_permission(&permission)
        .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    let updated = repository
        .update_with(permission.organization_id(), id, |mut current| {
            if let Some(name) = input.name {
                current.name = name;
            }
            if let Some(url) = input.base_url {
                current.catalog_mut().connection.base_url = Some(url);
            }
            if let Some(headers) = input.headers {
                let mut next = Headers::new();
                for header in headers {
                    let value = match header.value {
                        Some(value) => value,
                        None => current
                            .catalog()
                            .headers
                            .iter()
                            .find(|(key, _)| key.eq_ignore_ascii_case(&header.key))
                            .map(|(_, value)| value.clone())
                            .ok_or(IntegratedProviderRepositoryError::Stale)?,
                    };
                    next.insert(header.key, value);
                }
                current.catalog_mut().headers = next;
            }
            current.validate().map_err(|_| {
                IntegratedProviderRepositoryError::database(anyhow::anyhow!("invalid integration"))
            })?;
            Ok(current)
        })
        .await
        .map_err(management_error)?;
    Ok(IntegratedProvider::from(updated).into())
}

pub async fn replace_key(
    id: ID,
    api_key: String,
    authority: &AuthorizationContext,
    repository: &IntegratedProviderRepository,
    cipher: &Option<ProviderCredentialCipher>,
) -> Result<Payload<bool>, Error> {
    let permission = authority.member_permission().await?;
    let id = id.parse().map_err(|_| Error::invalid_input())?;
    let provider = repository
        .find_by_id(id)
        .await
        .map_err(management_error)?
        .ok_or_else(|| Error::message("Integration is unavailable."))?;
    provider
        .for_action(Action::IntegratedProviderCredentialReplace)
        .check_permission(&permission)
        .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    let key = ProviderApiKey::new(&api_key, cipher.as_ref().ok_or_else(Error::internal)?)
        .map_err(|_| Error::invalid_input())?;
    repository
        .update_with(permission.organization_id(), id, |mut current| {
            current.replace_credential(key);
            Ok(current)
        })
        .await
        .map_err(management_error)?;
    Ok(true.into())
}

pub async fn delete(
    id: ID,
    authority: &AuthorizationContext,
    repository: &IntegratedProviderRepository,
    routers: &RouterRepository,
) -> Result<Payload<bool>, Error> {
    let permission = authority.member_permission().await?;
    let id = id.parse().map_err(|_| Error::invalid_input())?;
    let Some(provider) = repository.find_by_id(id).await.map_err(management_error)? else {
        return Ok(false.into());
    };
    provider
        .for_action(Action::IntegratedProviderDelete)
        .check_permission(&permission)
        .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    match repository.delete(permission.organization_id(), id).await {
        Ok(_) => Ok(true.into()),
        Err(IntegratedProviderRepositoryError::RoutesInUse) => {
            let mut names = std::collections::BTreeSet::new();
            if Action::FacingModelRead
                .check_permission(&permission)
                .is_ok()
            {
                for model in repository.models(&provider).await.unwrap_or_default() {
                    names.extend(
                        routers
                            .facing_models_using(permission.organization_id(), model.id())
                            .await
                            .unwrap_or_default(),
                    );
                }
            }
            Err(Error::integrated_model_in_use(
                &names.into_iter().collect::<Vec<_>>(),
            ))
        }
        Err(error) => Err(management_error(error)),
    }
}

pub async fn update_model(
    provider_id: ID,
    id: ID,
    mut input: super::catalog::input::ModelCatalogCustomizeInput,
    authority: &AuthorizationContext,
    repository: &IntegratedProviderRepository,
) -> Result<Payload<super::IntegratedModel>, Error> {
    input.validify()?;
    let permission = authority.member_permission().await?;
    for action in [Action::IntegratedProviderRead, Action::IntegratedModelRead] {
        action
            .check_permission(&permission)
            .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    }
    let provider = repository
        .find_by_id(provider_id.parse().map_err(|_| Error::invalid_input())?)
        .await
        .map_err(management_error)?
        .ok_or_else(|| Error::message("Integration is unavailable."))?;
    let mut model = repository
        .model(&provider, id.parse().map_err(|_| Error::invalid_input())?)
        .await
        .map_err(management_error)?
        .ok_or_else(|| Error::message("Model is unavailable."))?;
    let mut defaults = model.catalog().clone();
    if input.path.is_some() {
        let protocol = defaults
            .selected_connection()
            .ok_or_else(Error::internal)?
            .0;
        if input
            .protocol
            .is_some_and(|value| Protocol::from(value) != protocol)
        {
            return Err(Error::invalid_input());
        }
        use super::input::TextModelProtocol as Text;
        input.protocol = Some(match protocol {
            Protocol::Openai => Text::OpenaiChatCompletions,
            Protocol::OpenaiResponses => Text::OpenaiResponses,
            Protocol::Anthropic => Text::AnthropicMessages,
            _ => return Err(Error::invalid_input()),
        });
    } else {
        input.protocol = None;
    }
    if let Some(headers) = &mut input.headers {
        for header in headers.iter_mut().filter(|header| header.value.is_empty()) {
            if let Some((_, previous)) = defaults
                .headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(&header.key))
            {
                header.value.clone_from(previous);
            }
        }
    }
    defaults.custom_fields.clear();
    let changed = input.apply_to(model.catalog_mut(), Some(&defaults))?;
    for field in &changed {
        let action = match field.as_str() {
            "input_price" | "output_price" | "cached_price" => Action::IntegratedModelPricingUpdate,
            _ => Action::IntegratedModelConfigurationUpdate,
        };
        model
            .for_action(action)
            .check_permission(&permission)
            .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    }
    model.validate()?;
    let saved = if changed.is_empty() {
        model
    } else {
        repository
            .update_model(model, &changed)
            .await
            .map_err(management_error)?
    };
    Ok(super::IntegratedModel(saved).into())
}

pub async fn add_model(
    provider_id: ID,
    catalog_key: ID,
    protocol: super::input::TextModelProtocol,
    authority: &AuthorizationContext,
    repository: &IntegratedProviderRepository,
    catalog: &CatalogRepository,
) -> Result<Payload<super::IntegratedModel>, Error> {
    let permission = authority.member_permission().await?;
    for action in [Action::IntegratedProviderRead, Action::IntegratedModelRead] {
        action
            .check_permission(&permission)
            .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    }
    let provider = repository
        .find_by_id(provider_id.parse().map_err(|_| Error::invalid_input())?)
        .await
        .map_err(management_error)?
        .ok_or_else(|| Error::message("Integration is unavailable."))?;
    provider
        .for_action(Action::IntegratedModelCreate)
        .check_permission(&permission)
        .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    let origin = provider
        .catalog_origin_id()
        .ok_or_else(Error::invalid_input)?;
    let key = catalog
        .provider_key(origin)
        .await
        .map_err(|_| Error::internal())?
        .ok_or_else(Error::invalid_input)?;
    let scope = CatalogScope {
        organization_id: permission.organization_id(),
        user_id: permission.user_id(),
    };
    let template = catalog
        .selected_models(&key, vec![catalog_key.to_string()], scope)
        .await
        .map_err(|_| Error::internal())?
        .remove(&catalog_key.to_string())
        .ok_or_else(|| Error::message("Model is unavailable."))?;
    let protocol = protocol.into();
    let mut model = IntegratedModel::try_from((&template, protocol))?;
    let connection = model
        .catalog_mut()
        .connections
        .get_mut(&protocol)
        .ok_or_else(Error::internal)?;
    let parent = &provider.catalog().connection;
    connection.base_url.clone_from(&parent.base_url);
    connection.endpoint.clone_from(&parent.endpoint);
    connection
        .timeout_ms
        .get_or_insert(parent.timeout_ms.unwrap_or(DEFAULT_REQUEST_TIMEOUT_MS));
    if connection.authentication.is_none() {
        connection.authentication.clone_from(&parent.authentication);
    }
    model.validate()?;
    model
        .initialize_id(&provider)
        .await
        .map_err(|_| Error::internal())?;
    Ok(super::IntegratedModel(
        repository
            .add_model(&provider, model)
            .await
            .map_err(management_error)?,
    )
    .into())
}

pub async fn set_model_enabled(
    provider_id: ID,
    model_id: ID,
    enabled: bool,
    authority: &AuthorizationContext,
    repository: &IntegratedProviderRepository,
    routers: &RouterRepository,
) -> Result<Payload<bool>, Error> {
    let permission = authority.member_permission().await?;
    let provider = repository
        .find_by_id(provider_id.parse().map_err(|_| Error::invalid_input())?)
        .await
        .map_err(management_error)?
        .ok_or_else(Error::invalid_input)?;
    let model = repository
        .model(
            &provider,
            model_id.parse().map_err(|_| Error::invalid_input())?,
        )
        .await
        .map_err(management_error)?
        .ok_or_else(Error::invalid_input)?;
    model
        .for_action(Action::IntegratedModelConfigurationUpdate)
        .check_permission(&permission)
        .map_err(compallm_core::authorization::error::AuthorizationError::from)?;
    match repository
        .set_model_enabled(provider.id(), model.id(), enabled)
        .await
    {
        Ok(found) => Ok(found.into()),
        Err(IntegratedProviderRepositoryError::RoutesInUse) => {
            let names = if Action::FacingModelRead
                .check_permission(&permission)
                .is_ok()
            {
                routers
                    .facing_models_using(permission.organization_id(), model.id())
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Err(Error::integrated_model_in_use(&names))
        }
        Err(error) => Err(management_error(error)),
    }
}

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
    let selected_ids = input
        .models
        .iter()
        .filter_map(|selected| selected.id.clone())
        .collect();
    let templates = catalog
        .selected_models(&input.provider_catalog_id, selected_ids, scope)
        .await
        .map_err(|_| Error::internal())?;
    let mut models = Vec::with_capacity(input.models.len());
    for selected in input.models {
        let protocol = selected.protocol.into();
        let mut model = if let Some(id) = selected.id {
            let mut model = templates
                .get(&id)
                .cloned()
                .ok_or_else(|| Error::message("An enabled model is unavailable."))?;
            if let Some(mut patch) = selected.configuration {
                patch.protocol = Some(selected.protocol);
                let defaults = model.clone();
                patch.apply_to(&mut model, Some(&defaults))?;
            }
            IntegratedModel::try_from((&model, protocol))?
        } else {
            let mut patch = selected.configuration.ok_or_else(Error::invalid_input)?;
            patch.protocol = Some(selected.protocol);
            let mut model = compallm_core::catalog::ModelCatalog::custom(
                String::new(),
                ServiceKind::Llm,
                protocol,
                connection.clone(),
            );
            model.id = format!("custom:{}", uuid::Uuid::new_v4());
            model
                .provider_catalog_id
                .clone_from(&input.provider_catalog_id);
            model.text = TextCapabilities {
                input: CapabilitySupport::supported(TextInput::default(), None),
                output: CapabilitySupport::supported(TextGeneration::default(), None),
            };
            patch.apply_to(&mut model, None)?;
            IntegratedModel::try_from((&model, protocol))?
        };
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
    provider.catalog_mut().name = template.name;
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

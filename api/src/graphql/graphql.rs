use super::{
    GraphqlContext, authentication,
    base_type::{Collection, Payload},
    error::Error,
    organization, policy,
};
use crate::http::{
    authentication::{AuthenticationContext, CookieDelivery, UserContext},
    authorization::AuthorizationContext,
};
use compallm_core::organization::invitation_service::InvitationService;
use compallm_core::{
    authentication::AuthService, authorization::rbac::RbacService,
    persistent::organization::OrganizationRepository,
};
use juniper::{
    Arguments, DefaultScalarValue, EmptySubscription, ExecutionResult, Executor, GraphQLType,
    GraphQLValue, GraphQLValueAsync, ID, Registry, RootNode, graphql_object,
};
use schemars::JsonSchema;
use std::sync::Arc;

pub struct Query;

#[graphql_object(name = "Query", context = GraphqlContext, scalar = DefaultScalarValue)]
impl Query {
    async fn facing_model(
        id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)]
        repository: &compallm_postgres::repository::facing_model::FacingModelRepository,
    ) -> Result<Option<Payload<super::facing_models::FacingModel>>, Error> {
        super::facing_models::query::get(id, authority, repository).await
    }
    /// Public global provider catalog; defaults to 20 providers and caps pages at 100.
    async fn provider_catalogs(
        search: Option<String>,
        filter: Option<super::provider::catalog::input::ProviderCatalogFilterInput>,
        order_by: Option<Vec<super::provider::catalog::input::ProviderCatalogOrderInput>>,
        first: Option<i32>,
        last: Option<i32>,
        before: Option<String>,
        after: Option<String>,
        offset: Option<i32>,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Collection<super::provider::catalog::ProviderCatalogSummary>, Error> {
        super::provider::catalog::query::list(
            search,
            filter,
            compallm_query::Pagination {
                first: if first.is_none() && last.is_none() {
                    Some(20)
                } else {
                    first
                },
                last,
                before: before.map(compallm_query::Cursor),
                after: after.map(compallm_query::Cursor),
                offset,
            },
            order_by,
            repository,
        )
        .await
    }
    /// Public provider defaults with a complete, unpaginated collection of database-ready models.
    async fn provider_catalog(
        id: ID,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Option<Payload<super::provider::catalog::ProviderCatalog>>, Error> {
        super::provider::catalog::query::get(id, repository).await
    }
    /// Public configuration defaults for one database-ready model, identified within its provider.
    async fn model_catalog(
        provider_catalog_id: ID,
        id: ID,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Option<Payload<super::provider::catalog::ModelCatalog>>, Error> {
        super::provider::catalog::query::model(provider_catalog_id, id, repository).await
    }

    async fn integrated_providers(
        first: Option<i32>,
        after: Option<String>,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)]
        repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
    ) -> Result<Collection<super::provider::IntegratedProvider>, Error> {
        super::provider::query::list(
            compallm_query::Pagination {
                first: Some(first.unwrap_or(20)),
                after: after.map(compallm_query::Cursor),
                ..Default::default()
            },
            authority,
            repository,
        )
        .await
    }
    async fn integrated_provider(
        id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)]
        repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
    ) -> Result<Option<Payload<super::provider::IntegratedProvider>>, Error> {
        super::provider::query::get(id, authority, repository).await
    }
    async fn effective_provider_catalogs(
        search: Option<String>,
        first: Option<i32>,
        after: Option<String>,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Collection<super::provider::catalog::ProviderCatalogSummary>, Error> {
        super::provider::catalog::query::effective_list(search, first, after, authority, repository)
            .await
    }
    async fn effective_provider_catalog(
        id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Option<Payload<super::provider::catalog::ProviderCatalog>>, Error> {
        super::provider::catalog::query::effective_get(id, authority, repository).await
    }
    async fn effective_model_catalog(
        provider_catalog_id: ID,
        id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Option<Payload<super::provider::catalog::ModelCatalog>>, Error> {
        super::provider::catalog::query::effective_model(
            provider_catalog_id,
            id,
            authority,
            repository,
        )
        .await
    }

    async fn passkeys(
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] repository: &Box<
            dyn compallm_core::persistent::passkey::PasskeyRepository,
        >,
    ) -> Result<Collection<authentication::passkey::PasskeySummary>, Error> {
        authentication::passkey::query::list(user, identity, repository.as_ref()).await
    }

    async fn analytic_user_profile(
        key: String,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] repository: &Box<
            dyn compallm_core::persistent::analytics::AnalyticsRepository,
        >,
    ) -> Result<Option<Payload<super::analytics::AnalyticUserProfile>>, Error> {
        super::analytics::query::get(key, user, repository.as_ref()).await
    }
    async fn onboarding_context(
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] repository: &Box<
            dyn compallm_core::persistent::onboarding::OnboardingRepository,
        >,
    ) -> Result<Option<Payload<super::onboarding::OnboardingContext>>, Error> {
        super::onboarding::query::context(user, repository.as_ref()).await
    }
    async fn organization_onboarding_settings(
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &Box<
            dyn compallm_core::persistent::onboarding::OnboardingRepository,
        >,
    ) -> Result<Payload<super::onboarding::OrganizationOnboardingSettings>, Error> {
        super::onboarding::query::settings(authority, repository.as_ref()).await
    }

    async fn invitation_context(
        #[graphql(context)] service: &InvitationService,
        #[graphql(context)] identity: &AuthenticationContext,
    ) -> Result<Payload<organization::invitation::InvitationContext>, Error> {
        organization::invitation::query::context(service, identity).await
    }
    async fn invitations(
        first: Option<i32>,
        after: Option<String>,
        #[graphql(context)] repository: &Box<
            dyn compallm_core::persistent::invitation::InvitationRepository,
        >,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Collection<organization::invitation::Invitation>, Error> {
        organization::invitation::query::list(
            compallm_query::Pagination {
                first: Some(first.unwrap_or(20)),
                after: after.map(compallm_query::Cursor),
                ..Default::default()
            },
            repository.as_ref(),
            authority,
        )
        .await
    }

    async fn me(
        #[graphql(context)] user: &UserContext,
    ) -> Result<Payload<super::user::me::Me>, Error> {
        super::user::me::query::get(user).await
    }

    async fn organization_profile(
        id: ID,
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] identity: &AuthenticationContext,
    ) -> Result<Option<Payload<organization::Organization>>, Error> {
        organization::query::profile(id, repository.as_ref(), identity).await
    }

    /// Read an active user profile using verified user identity.
    async fn user_profile(
        id: ID,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] repository: &Box<dyn compallm_core::persistent::user::UserRepository>,
    ) -> Result<Option<Payload<super::user::User>>, Error> {
        super::user::query::profile(id, user, repository.as_ref()).await
    }

    /// Return the signed-in user's personal preferences; missing rows use Core defaults without a write.
    async fn user_preferences(
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] repository: &Box<
            dyn compallm_core::persistent::preference::user::UserPreferenceRepository,
        >,
    ) -> Result<Payload<super::preference::user::UserPreferences>, Error> {
        super::preference::user::query::get(user, repository.as_ref()).await
    }

    /// Return the system-owned organization policy action catalog.
    async fn organization_policy_actions(
        #[graphql(context)] user: &UserContext,
    ) -> Result<Collection<policy::PolicyAction>, Error> {
        policy::query::list(user).await
    }

    /// Return the verified current session identity.
    async fn session(
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] sessions: &Box<
            dyn compallm_core::persistent::session::SessionRepository,
        >,
        #[graphql(context)] identity: &AuthenticationContext,
    ) -> Result<Payload<authentication::Session>, Error> {
        authentication::query::session(user, repository.as_ref(), sessions.as_ref(), identity).await
    }

    async fn sessions(
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] repository: &Box<
            dyn compallm_core::persistent::session::SessionRepository,
        >,
        #[graphql(context)] identity: &AuthenticationContext,
        first: Option<i32>,
        after: Option<String>,
    ) -> Result<Collection<authentication::Session>, Error> {
        authentication::query::sessions(
            user,
            repository,
            identity,
            compallm_query::Pagination {
                first: Some(first.unwrap_or(20)),
                after: after.map(compallm_query::Cursor),
                ..Default::default()
            },
        )
        .await
    }

    /// Return the active organization from verified user authority.
    async fn organization(
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] identity: &AuthenticationContext,
    ) -> Result<Payload<organization::Organization>, Error> {
        organization::query::get(user, repository.as_ref(), identity).await
    }

    async fn members(
        current_user_first: Option<bool>,
        filter: Option<organization::member::input::MemberFilterInput>,
        order_by: Option<Vec<organization::member::input::MemberOrderInput>>,
        first: Option<i32>,
        last: Option<i32>,
        before: Option<String>,
        after: Option<String>,
        offset: Option<i32>,
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Collection<organization::member::Member>, Error> {
        organization::member::query::list(
            filter,
            order_by,
            compallm_query::Pagination {
                first: first.or(if last.is_none() && before.is_none() {
                    Some(20)
                } else {
                    None
                }),
                last: last.or(if first.is_none() && before.is_some() {
                    Some(20)
                } else {
                    None
                }),
                before: before.map(compallm_query::Cursor),
                after: after.map(compallm_query::Cursor),
                offset,
            },
            current_user_first.unwrap_or(false),
            repository,
            authority,
        )
        .await
    }

    /// Find visible role metadata in the active organization.
    async fn role(
        id: ID,
        #[graphql(default = false)] include_unseen: bool,
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Option<Payload<organization::role::Role>>, Error> {
        organization::role::query::get(id, include_unseen, repository, authority).await
    }

    /// Return the complete visible role metadata collection, ordered by ID.
    async fn roles(
        #[graphql(default = false)] include_unseen: bool,
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Collection<organization::role::Role>, Error> {
        organization::role::query::list(include_unseen, repository, authority).await
    }

    /// Find visible group metadata in the active organization.
    async fn group(
        id: ID,
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Option<Payload<organization::group::Group>>, Error> {
        organization::group::query::get(id, repository, authority).await
    }

    /// Return the complete visible group metadata collection, ordered by ID.
    async fn groups(
        #[graphql(context)] repository: &Box<dyn OrganizationRepository>,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Collection<organization::group::Group>, Error> {
        organization::group::query::list(repository, authority).await
    }
}

pub struct Mutation;

#[graphql_object(context = GraphqlContext, scalar = DefaultScalarValue)]
impl Mutation {
    async fn facing_model_route_remove(
        facing_model_id: ID,
        router_id: ID,
        route_id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)]
        models: &compallm_postgres::repository::facing_model::FacingModelRepository,
        #[graphql(context)] routers: &compallm_postgres::repository::router::RouterRepository,
    ) -> Result<Payload<super::facing_models::FacingModel>, Error> {
        super::facing_models::mutation::remove_route(
            facing_model_id,
            router_id,
            route_id,
            authority,
            models,
            routers,
        )
        .await
    }
    async fn provider_logo_upload(
        input: super::user::input::ImageUploadInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] storage: &Option<std::sync::Arc<compallm_storage::S3Storage>>,
    ) -> Result<Payload<super::provider::mutation::ProviderLogoUpload>, Error> {
        super::provider::mutation::logo(input, authority, storage).await
    }

    async fn integrated_provider_create(
        input: super::provider::input::ProviderCreateFromCatalogInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] catalog: &compallm_postgres::catalog::repository::CatalogRepository,
        #[graphql(context)] service: &compallm_core::integrated::CreationService<'static>,
        #[graphql(context)] cipher: &Option<compallm_core::integrated::ProviderCredentialCipher>,
        #[graphql(context)] storage: &Option<std::sync::Arc<compallm_storage::S3Storage>>,
    ) -> Result<Payload<super::provider::IntegratedProvider>, Error> {
        super::provider::mutation::create(input, authority, catalog, service, cipher, storage).await
    }

    async fn integrated_provider_update(
        id: ID,
        input: super::provider::input::ProviderPatchInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
    ) -> Result<Payload<super::provider::IntegratedProvider>, Error> {
        super::provider::mutation::update(id, input, authority, repository).await
    }

    async fn integrated_provider_replace_key(
        id: ID,
        api_key: String,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
        #[graphql(context)] cipher: &Option<compallm_core::integrated::ProviderCredentialCipher>,
    ) -> Result<Payload<bool>, Error> {
        super::provider::mutation::replace_key(id, api_key, authority, repository, cipher).await
    }

    async fn integrated_provider_delete(
        id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
        #[graphql(context)] routers: &compallm_postgres::repository::router::RouterRepository,
    ) -> Result<Payload<bool>, Error> {
        super::provider::mutation::delete(id, authority, repository, routers).await
    }

    async fn integrated_model_update(
        provider_id: ID,
        id: ID,
        input: super::provider::catalog::input::ModelCatalogCustomizeInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
    ) -> Result<Payload<super::provider::IntegratedModel>, Error> {
        super::provider::mutation::update_model(provider_id, id, input, authority, repository).await
    }

    async fn integrated_model_add(
        provider_id: ID,
        catalog_key: ID,
        protocol: super::provider::input::TextModelProtocol,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
        #[graphql(context)] catalog: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Payload<super::provider::IntegratedModel>, Error> {
        super::provider::mutation::add_model(
            provider_id,
            catalog_key,
            protocol,
            authority,
            repository,
            catalog,
        )
        .await
    }

    async fn integrated_model_set_enabled(
        provider_id: ID,
        model_id: ID,
        enabled: bool,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
        #[graphql(context)] routers: &compallm_postgres::repository::router::RouterRepository,
    ) -> Result<Payload<bool>, Error> {
        super::provider::mutation::set_model_enabled(
            provider_id,
            model_id,
            enabled,
            authority,
            repository,
            routers,
        )
        .await
    }

    async fn integrated_model_remove(
        integrated_provider_id: ID,
        integrated_model_id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
        #[graphql(context)] routers: &compallm_postgres::repository::router::RouterRepository,
    ) -> Result<Payload<bool>, Error> {
        super::provider::mutation::remove_model(
            integrated_provider_id,
            integrated_model_id,
            authority,
            repository,
            routers,
        )
        .await
    }

    async fn model_catalog_customize(
        provider_catalog_id: ID,
        id: ID,
        input: super::provider::catalog::input::ModelCatalogCustomizeInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Payload<super::provider::catalog::ModelCatalog>, Error> {
        super::provider::catalog::mutation::customize(
            provider_catalog_id,
            id,
            input,
            authority,
            repository,
        )
        .await
    }
    async fn model_catalog_create(
        provider_catalog_id: ID,
        input: super::provider::catalog::input::ModelCatalogCreateInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Payload<super::provider::catalog::ModelCatalog>, Error> {
        super::provider::catalog::mutation::create(
            provider_catalog_id,
            input,
            authority,
            repository,
        )
        .await
    }
    async fn model_catalog_reset(
        provider_catalog_id: ID,
        id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Payload<super::provider::catalog::ModelCatalog>, Error> {
        super::provider::catalog::mutation::reset(provider_catalog_id, id, authority, repository)
            .await
    }
    async fn model_catalog_delete(
        provider_catalog_id: ID,
        id: ID,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] repository: &compallm_postgres::catalog::repository::CatalogRepository,
    ) -> Result<Payload<bool>, Error> {
        super::provider::catalog::mutation::delete(provider_catalog_id, id, authority, repository)
            .await
    }

    async fn passkey_registration_start(
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::authentication::passkey::PasskeyService,
    ) -> Result<Payload<authentication::passkey::PasskeyCeremony>, Error> {
        authentication::passkey::mutation::registration_start(user, identity, service).await
    }
    async fn passkey_registration_finish(
        input: authentication::passkey::input::PasskeyFinishInput,
        name: authentication::passkey::input::PasskeyRegistrationInput,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::authentication::passkey::PasskeyService,
    ) -> Result<Payload<authentication::passkey::PasskeySummary>, Error> {
        authentication::passkey::mutation::registration_finish(input, name, user, identity, service)
            .await
    }
    async fn passkey_update(
        id: ID,
        input: authentication::passkey::input::PasskeyRegistrationInput,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::authentication::passkey::PasskeyService,
    ) -> Result<Payload<authentication::passkey::PasskeySummary>, Error> {
        authentication::passkey::mutation::update(id, input, user, identity, service).await
    }
    async fn passkey_authentication_start(
        #[graphql(default = authentication::input::AuthenticationPurpose::Login)]
        purpose: authentication::input::AuthenticationPurpose,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::authentication::passkey::PasskeyService,
    ) -> Result<Payload<authentication::passkey::PasskeyCeremony>, Error> {
        authentication::passkey::mutation::authentication_start(purpose, user, service).await
    }
    async fn passkey_authentication_finish(
        #[graphql(context)] user: &UserContext,
        input: authentication::passkey::input::PasskeyFinishInput,
        #[graphql(context)] cookies: &CookieDelivery,
        #[graphql(context)] service: &compallm_core::authentication::passkey::PasskeyService,
        #[graphql(context)] identity: &AuthenticationContext,
    ) -> Result<Payload<authentication::SessionCredentials>, Error> {
        authentication::passkey::mutation::authentication_finish(
            input, user, cookies, service, identity,
        )
        .await
    }
    async fn passkey_remove(
        id: ID,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::authentication::passkey::PasskeyService,
    ) -> Result<Payload<ID>, Error> {
        authentication::passkey::mutation::remove(id, user, identity, service).await
    }
    async fn analytic_user_profile_put(
        input: super::analytics::input::AnalyticUserProfilePutInput,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::analytics::AnalyticsService,
    ) -> Result<Payload<super::analytics::AnalyticUserProfile>, Error> {
        super::analytics::mutation::put(input, user, service).await
    }
    async fn organization_onboarding_settings_update(
        input: super::onboarding::input::OrganizationOnboardingSettingsInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] service: &compallm_core::onboarding::OnboardingService,
    ) -> Result<Payload<super::onboarding::OrganizationOnboardingSettings>, Error> {
        super::onboarding::mutation::settings(input, authority, service).await
    }
    async fn onboarding_advance(
        #[graphql(default = false)] back: bool,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::onboarding::OnboardingService,
    ) -> Result<Payload<super::onboarding::OnboardingContext>, Error> {
        super::onboarding::mutation::advance(back, user, service).await
    }
    async fn onboarding_complete(
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::onboarding::OnboardingService,
    ) -> Result<Payload<super::onboarding::OnboardingContext>, Error> {
        super::onboarding::mutation::complete(user, service).await
    }
    async fn onboarding_present(
        #[graphql(default = false)] manual: bool,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::onboarding::OnboardingService,
    ) -> Result<Payload<super::onboarding::OnboardingContext>, Error> {
        super::onboarding::mutation::present(manual, user, service).await
    }

    async fn invitation_create_many(
        input: organization::invitation::input::InvitationBatchCreateInput,
        #[graphql(context)] service: &InvitationService,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Collection<organization::invitation::InvitationIssued>, Error> {
        organization::invitation::mutation::create_many(input, service, authority, cookies).await
    }

    async fn invitation_create(
        input: organization::invitation::input::InvitationCreateInput,
        #[graphql(context)] service: &InvitationService,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Payload<organization::invitation::InvitationIssued>, Error> {
        organization::invitation::mutation::create(input, service, authority, cookies).await
    }
    async fn invitation_revoke(
        id: ID,
        #[graphql(context)] service: &InvitationService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<organization::invitation::Invitation>, Error> {
        organization::invitation::mutation::revoke(id, service, authority).await
    }

    async fn organization_profile_update(
        input: organization::input::OrganizationProfileUpdateInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] service: &compallm_core::organization::profile_service::ProfileService,
    ) -> Result<Payload<organization::Organization>, Error> {
        organization::mutation::update(input, authority, service).await
    }
    async fn generate_org_avatar_url(
        input: super::user::input::ImageUploadInput,
        #[graphql(context)] authority: &AuthorizationContext,
        #[graphql(context)] service: &compallm_core::organization::profile_service::ProfileService,
    ) -> Result<Payload<super::user::AvatarUpload>, Error> {
        organization::mutation::generate(input, authority, service).await
    }

    async fn group_update(
        id: ID,
        input: organization::group::input::GroupUpdateInput,
        #[graphql(context)] service: &RbacService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<organization::group::Group>, Error> {
        organization::group::mutation::update(id, input, service, authority).await
    }
    async fn group_delete(
        id: ID,
        #[graphql(context)] service: &RbacService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<bool>, Error> {
        organization::group::mutation::delete(id, service, authority).await
    }

    /// Update the current user's display name and confirm an uploaded avatar.
    async fn user_profile_update(
        input: super::user::input::UserProfileUpdateInput,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::user::ProfileService,
    ) -> Result<Payload<super::user::User>, Error> {
        super::user::mutation::update(input, user, service).await
    }
    /// Authorize a direct JPEG/PNG/WebP avatar upload up to 5 MiB for five minutes.
    async fn generate_url_avatar_url(
        input: super::user::input::ImageUploadInput,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::user::ProfileService,
    ) -> Result<Payload<super::user::AvatarUpload>, Error> {
        super::user::mutation::generate_url_avatar_url(input, user, service).await
    }

    /// Atomically patch the signed-in user's preferences, preserving omitted fields.
    async fn user_preferences_update(
        input: super::preference::user::input::UserPreferencesPatchInput,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::preference::UserPreferenceService,
    ) -> Result<Payload<super::preference::user::UserPreferences>, Error> {
        super::preference::user::mutation::update(input, user, service).await
    }
    /// Restore selected preference groups, or ALL alone, to Core defaults.
    async fn user_preferences_reset(
        groups: Vec<super::preference::user::input::UserPreferenceGroup>,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] service: &compallm_core::preference::UserPreferenceService,
    ) -> Result<Payload<super::preference::user::UserPreferences>, Error> {
        super::preference::user::mutation::reset(groups, user, service).await
    }

    /// Request a signup email challenge; reject existing accounts before sending.
    async fn email_signup_request(
        input: authentication::input::EmailInput,
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] invitations: &InvitationService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Payload<authentication::EmailChallenge>, Error> {
        authentication::mutation::signup_email_request(input, auth, invitations, identity, cookies)
            .await
    }

    /// Confirm the verified signup challenge and create the account and session.
    async fn email_signup_confirm(
        input: authentication::input::EmailCodeInput,
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] invitations: &InvitationService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Payload<authentication::SessionCredentials>, Error> {
        authentication::mutation::signup_email_confirm(input, auth, invitations, identity, cookies)
            .await
    }

    /// Request a signin email challenge for an existing active account.
    async fn email_signin_request(
        input: authentication::input::EmailInput,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] invitations: &InvitationService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Payload<authentication::EmailChallenge>, Error> {
        authentication::mutation::signin_email_request(
            input,
            auth,
            invitations,
            identity,
            cookies,
            user,
        )
        .await
    }

    /// Confirm the verified signin challenge and create a scoped session.
    async fn email_signin_confirm(
        input: authentication::input::EmailCodeInput,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] invitations: &InvitationService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Payload<authentication::SessionCredentials>, Error> {
        authentication::mutation::signin_email_confirm(
            input,
            auth,
            invitations,
            identity,
            cookies,
            user,
        )
        .await
    }

    /// Refresh using explicit refresh Bearer authority; leave browser cookies unchanged.
    async fn session_refresh(
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Payload<authentication::SessionCredentials>, Error> {
        authentication::mutation::session_refresh(auth, identity, cookies).await
    }
    /// Revoke one other session belonging to the authenticated account.
    async fn session_revoke_other(
        id: ID,
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] user: &UserContext,
    ) -> Result<Payload<bool>, Error> {
        authentication::mutation::session_revoke_other(id, auth, identity, user).await
    }
    /// Revoke all other account sessions, retaining this login.
    async fn session_revoke_others(
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] user: &UserContext,
    ) -> Result<Payload<bool>, Error> {
        authentication::mutation::session_revoke_others(auth, identity, user).await
    }

    /// Revoke the current session and clear its cookies after success.
    async fn session_revoke(
        #[graphql(context)] auth: &AuthService,
        #[graphql(context)] identity: &AuthenticationContext,
        #[graphql(context)] user: &UserContext,
        #[graphql(context)] cookies: &CookieDelivery,
    ) -> Result<Payload<bool>, Error> {
        authentication::mutation::session_revoke(auth, identity, user, cookies).await
    }

    /// Create a role in the verified active organization.
    async fn role_create(
        input: organization::role::input::RoleCreateInput,
        #[graphql(context)] service: &RbacService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<organization::role::Role>, Error> {
        organization::role::mutation::create(input, service, authority).await
    }

    async fn role_assign(
        id: ID,
        member_id: ID,
        #[graphql(context)] service: &RbacService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<organization::role::Role>, Error> {
        organization::role::mutation::assign(id, member_id, service, authority).await
    }

    async fn role_delete(
        id: ID,
        #[graphql(context)] service: &RbacService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<bool>, Error> {
        organization::role::mutation::delete(id, service, authority).await
    }

    async fn role_update(
        id: ID,
        input: organization::role::input::RoleUpdateInput,
        #[graphql(context)] service: &RbacService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<organization::role::Role>, Error> {
        organization::role::mutation::update(id, input, service, authority).await
    }

    /// Create a group and its initial role assignments in the verified active organization.
    async fn group_create(
        input: organization::group::input::GroupCreateInput,
        #[graphql(context)] service: &RbacService,
        #[graphql(context)] authority: &AuthorizationContext,
    ) -> Result<Payload<organization::group::Group>, Error> {
        organization::group::mutation::create(input, service, authority).await
    }
}

pub type ApplicationSchema =
    Arc<RootNode<RegisteredQuery, Mutation, EmptySubscription<GraphqlContext>>>;

/// Construct the shared schema without storing any caller or service state.
pub fn build_schema(max_depth: usize, max_fields: usize, max_tokens: usize) -> ApplicationSchema {
    Arc::new(
        RootNode::new(RegisteredQuery, Mutation, EmptySubscription::new())
            .limit_depth(max_depth)
            .limit_fields(max_fields)
            .limit_tokens(max_tokens),
    )
}

pub struct RegisteredQuery;

// Juniper discovers types through root fields. Register reusable contracts in
// that same schema without inventing executable operations to make them reachable.
impl GraphQLType for RegisteredQuery {
    fn name(info: &()) -> Option<juniper::ArcStr> {
        Query::name(info)
    }

    fn meta(info: &(), registry: &mut Registry) -> juniper::meta::MetaType {
        use super::{
            authentication,
            provider::{catalog, input},
        };
        registry.get_type::<super::error::ValidationIssue>(&());
        registry.get_type::<super::provider::catalog::input::ModelCatalogEffectiveLimitsInput>(&());
        registry.get_type::<authentication::input::EmailInput>(&());
        registry.get_type::<authentication::input::EmailCodeInput>(&());
        registry.get_type::<input::ProvidersCreateInput>(&());
        registry.get_type::<input::ProviderApiProtocol>(&());
        registry.get_type::<input::ProviderReplaceInput>(&());
        registry.get_type::<input::ProviderPatchInput>(&());
        registry.get_type::<catalog::ProviderCatalog>(&());
        registry.get_type::<super::user::input::ProfileUpdateInput>(&());
        registry.get_type::<super::user::input::ImageUploadInput>(&());
        registry.get_type::<super::organization::input::OrganizationSettingsUpdateInput>(&());
        registry.get_type::<super::chat::input::ChatCreateInput>(&());
        registry.get_type::<super::user::input::CredentialCreateInput>(&());
        registry.get_type::<super::organization::input::SpendingLimitInput>(&());
        registry.get_type::<super::organization::input::ReportingScheduleInput>(&());
        Query::meta(info, registry)
    }
}

impl GraphQLValue for RegisteredQuery {
    type Context = GraphqlContext;
    type TypeInfo = ();

    fn type_name(&self, info: &()) -> Option<juniper::ArcStr> {
        Query.type_name(info)
    }

    fn concrete_type_name(&self, context: &Self::Context, info: &()) -> String {
        Query.concrete_type_name(context, info)
    }

    fn resolve_field(
        &self,
        info: &(),
        field_name: &str,
        arguments: &Arguments,
        executor: &Executor<Self::Context>,
    ) -> ExecutionResult {
        Query.resolve_field(info, field_name, arguments, executor)
    }
}

impl GraphQLValueAsync for RegisteredQuery {
    fn resolve_field_async<'a>(
        &'a self,
        info: &'a (),
        field_name: &'a str,
        arguments: &'a Arguments,
        executor: &'a Executor<Self::Context>,
    ) -> juniper::BoxFuture<'a, ExecutionResult> {
        Query.resolve_field_async(info, field_name, arguments, executor)
    }
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct Inputs {
    provider_create_from_template: super::provider::input::ProviderCreateFromCatalogInput,
    effective_model_limits: super::provider::catalog::input::ModelCatalogEffectiveLimitsInput,
    model_catalog_create: super::provider::catalog::input::ModelCatalogCreateInput,
    model_catalog_customize: super::provider::catalog::input::ModelCatalogCustomizeInput,
    model_catalog_filter: super::provider::catalog::input::ModelCatalogFilterInput,
    provider_catalog_filter: super::provider::catalog::input::ProviderCatalogFilterInput,
    provider_catalog_order: super::provider::catalog::input::ProviderCatalogOrderInput,
    passkey_registration: authentication::passkey::input::PasskeyRegistrationInput,
    passkey_finish: authentication::passkey::input::PasskeyFinishInput,
    analytic_user_profile_put: super::analytics::input::AnalyticUserProfilePutInput,
    onboarding_link: super::onboarding::input::OnboardingLinkInput,
    organization_onboarding_settings: super::onboarding::input::OrganizationOnboardingSettingsInput,
    invitation_batch_create: organization::invitation::input::InvitationBatchCreateInput,
    invitation_create: organization::invitation::input::InvitationCreateInput,
    user_preferences_patch: super::preference::user::input::UserPreferencesPatchInput,
    credential_create: super::user::input::CredentialCreateInput,
    spending_limit: super::organization::input::SpendingLimitInput,
    reporting_schedule: super::organization::input::ReportingScheduleInput,
    organization_profile_update: organization::input::OrganizationProfileUpdateInput,
    user_profile_update: super::user::input::UserProfileUpdateInput,
    form_0: super::user::input::ProfileUpdateInput,
    form_2: super::user::input::ImageUploadInput,
    form_3: super::organization::input::OrganizationSettingsUpdateInput,
    form_4: super::chat::input::ChatCreateInput,

    role_create: super::organization::role::input::RoleCreateInput,
    role_update: super::organization::role::input::RoleUpdateInput,
    group_create: super::organization::group::input::GroupCreateInput,
    group_update: super::organization::group::input::GroupUpdateInput,
    member_filter: organization::member::input::MemberFilterInput,
    member_order: organization::member::input::MemberOrderInput,
    email: super::authentication::input::EmailInput,
    code: super::authentication::input::EmailCodeInput,
    provider_create: super::provider::input::ProvidersCreateInput,
    provider_replace: super::provider::input::ProviderReplaceInput,
    provider_patch: super::provider::input::ProviderPatchInput,
}

pub(crate) fn validation_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(Inputs))
        .expect("serializable GraphQL validation schema")
}

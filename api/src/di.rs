use crate::{
    graphql::{ApplicationSchema, build_schema},
    http::{authentication::AuthenticationSettings, middleware::AuthenticationMiddleware},
};
use compallm_core::{
    authentication::{AuthError, AuthService, TokenLifetimes},
    authorization::rbac::RbacService,
    integrated::ProviderCredentialCipher,
    mail::EmailService,
    organization::{ConfigService, CreationService},
    persistent::dictionary::DictionaryRepository,
    persistent::session::SessionRepository,
    persistent::{DbContext, organization::OrganizationRepository, user::UserRepository},
    user::RegistrationService,
};
use compallm_postgres::postgres_connection::PostgresConnection;
use loco_rs::{app::AppContext, environment::Environment};
use serde::Deserialize;
use std::{path::PathBuf, sync::OnceLock, time::Duration};
use tokio::sync::OnceCell;

static DI: OnceCell<Di> = OnceCell::const_new();

/// HTTP cookie policy and GraphQL request bounds from application configuration.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GraphqlSettings {
    pub cookie_secure: bool,
    pub public_origin: String,
    pub passkey_rp_id: String,
    pub passkey_origin: String,
    pub max_body_bytes: usize,
    pub max_depth: usize,
    pub max_fields: usize,
    pub max_tokens: usize,
}

impl Default for GraphqlSettings {
    fn default() -> Self {
        Self {
            cookie_secure: true,
            public_origin: String::new(),
            passkey_rp_id: String::new(),
            passkey_origin: String::new(),
            max_body_bytes: 65_536,
            max_depth: 24,
            max_fields: 512,
            max_tokens: 15_000,
        }
    }
}

#[derive(Deserialize)]
pub struct AuthSettings {
    pub jwt_secret: String,
    pub user_token_ttl_seconds: u64,
    pub refresh_token_ttl_seconds: u64,
}

#[derive(Deserialize)]
struct Settings {
    auth: AuthSettings,
    #[serde(default)]
    router: RouterSettings,
    #[serde(default)]
    provider_credential_secret: Option<String>,
    #[serde(default)]
    graphql: GraphqlSettings,
    #[serde(default)]
    smtp: Option<compallm_mailing::SmtpSettings>,
    #[serde(default)]
    s3: Option<compallm_storage::S3Settings>,
    #[serde(default)]
    slatedb: SlateDbSettings,
}

/// Where the router records LLM usage.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SlateDbSettings {
    endpoint: String,
    password: String,
    /// Each API process needs its own directory, and it must survive a restart.
    wal_dir: PathBuf,
    wal_max_bytes: u64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RouterSettings {
    route_unavailable_duration_seconds: Option<u64>,
}

impl RouterSettings {
    fn route_unavailable_duration(&self) -> Duration {
        Duration::from_secs(self.route_unavailable_duration_seconds.unwrap_or(300))
    }
}

/// Own all application dependencies in one permanent container.
pub struct Di {
    providers: compallm_postgres::repository::integrated_provider::IntegratedProviderRepository,
    routers: compallm_postgres::repository::router::RouterRepository,
    facing_models: compallm_postgres::repository::facing_model::FacingModelRepository,
    provider_cipher: Option<ProviderCredentialCipher>,
    provider_creation: OnceLock<Box<compallm_core::integrated::CreationService<'static>>>,
    catalog: compallm_postgres::catalog::repository::CatalogRepository,
    db: Box<DbContext>,
    storage: Option<Box<dyn compallm_core::persistent::storage::user_space::UserStorageSpace>>,
    s3: Option<std::sync::Arc<compallm_storage::S3Storage>>,
    org_storage:
        Option<Box<dyn compallm_core::persistent::storage::org_space::OrganizationStorage>>,
    org_profile: OnceLock<Box<compallm_core::organization::profile_service::ProfileService>>,
    analytics: Box<dyn compallm_core::persistent::analytics::AnalyticsRepository>,
    onboarding: Box<dyn compallm_core::persistent::onboarding::OnboardingRepository>,
    analytics_service: OnceLock<Box<compallm_core::analytics::AnalyticsService>>,
    onboarding_service: OnceLock<Box<compallm_core::onboarding::OnboardingService>>,
    pub cleanup_cancellation: hero::cancellation::CancellationToken,
    passkey_repository: Box<dyn compallm_core::persistent::passkey::PasskeyRepository>,
    passkeys: OnceLock<Box<compallm_core::authentication::passkey::PasskeyService>>,
    users: Box<dyn UserRepository>,
    user_preferences:
        Box<dyn compallm_core::persistent::preference::user::UserPreferenceRepository>,
    user_preference_service: OnceLock<Box<compallm_core::preference::UserPreferenceService>>,
    organizations: Box<dyn OrganizationRepository>,
    sessions: Box<dyn SessionRepository>,
    invitations: Box<dyn compallm_core::persistent::invitation::InvitationRepository>,
    dictionaries: Box<dyn DictionaryRepository>,
    email: Option<Box<dyn EmailService>>,
    mailing: Option<Box<compallm_mailing::MailingService>>,
    mailing_email: OnceLock<Box<dyn EmailService>>,
    mailing_worker: OnceLock<Box<crate::workers::mailing::MailingWorker>>,
    settings: AuthSettings,
    graphql_settings: GraphqlSettings,
    route_unavailable_duration: Duration,
    slatedb: SlateDbSettings,
    graphql: OnceLock<ApplicationSchema>,
    authentication: OnceLock<AuthenticationMiddleware>,
    // Filled after Di reaches its permanent address so services can borrow it.
    auth: OnceLock<Box<AuthService>>,
    invitation_service:
        OnceLock<Box<compallm_core::organization::invitation_service::InvitationService>>,
    registration: OnceLock<Box<RegistrationService>>,
    organization_creation: OnceLock<Box<CreationService>>,
    organization_config: OnceLock<Box<ConfigService>>,
    rbac: OnceLock<Box<RbacService>>,
    profile: OnceLock<Box<compallm_core::user::ProfileService>>,
}

impl Di {
    pub fn instance() -> &'static Self {
        DI.get()
            .expect("Di::init must finish before using dependencies")
    }

    // Loco owns this framework error type; keep its required API at this boundary.
    #[allow(clippy::result_large_err)]
    pub async fn init(ctx: &AppContext) -> loco_rs::Result<&'static Self> {
        let di = DI
            .get_or_try_init(|| async {
                let settings: Settings =
                    serde_json::from_value(ctx.config.settings.clone().ok_or_else(|| {
                        loco_rs::Error::Message("auth settings are missing".into())
                    })?)?;
                let route_unavailable_duration = settings.router.route_unavailable_duration();
                let db = PostgresConnection::context(ctx.db.clone());
                let mailing = settings
                    .smtp
                    .filter(|settings| settings.enabled)
                    .map(compallm_mailing::MailingService::new)
                    .transpose()
                    .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
                let secret = settings
                    .provider_credential_secret
                    .or_else(|| std::env::var("PROVIDER_CREDENTIAL_SECRET").ok());
                let provider_cipher = secret
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .map(|value| {
                        if ctx.environment == Environment::Development && value == "shh" {
                            ProviderCredentialCipher::new(&value.repeat(12))
                        } else {
                            ProviderCredentialCipher::new(value)
                        }
                    })
                    .transpose()
                    .map_err(|_| {
                        loco_rs::Error::Message(
                            "PROVIDER_CREDENTIAL_SECRET must be at least 32 bytes".into(),
                        )
                    })?;
                let mut di = Self::with_provider_cipher(
                    db,
                    settings.auth,
                    settings.graphql,
                    None,
                    provider_cipher,
                    route_unavailable_duration,
                );
                di.mailing = mailing.map(Box::new);
                di.slatedb = settings.slatedb;
                if let Some(settings) = settings.s3.filter(|settings| settings.enabled) {
                    let s3 = std::sync::Arc::new(
                        compallm_storage::S3Storage::new(settings)
                            .map_err(|error| loco_rs::Error::Message(error.to_string()))?,
                    );
                    di = di.with_s3_storage(s3);
                }
                DbContext::initialize_default(di.db.postgres().scoped())
                    .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
                Ok::<_, loco_rs::Error>(di)
            })
            .await?;
        di.initialize_services()
            .map_err(|error| loco_rs::Error::Message(error.to_string()))?;
        Ok(di)
    }

    pub fn new(
        db: DbContext,
        settings: AuthSettings,
        graphql_settings: GraphqlSettings,
        email: Option<Box<dyn EmailService>>,
    ) -> Self {
        let cipher = std::env::var("PROVIDER_CREDENTIAL_SECRET")
            .ok()
            .and_then(|secret| ProviderCredentialCipher::new(&secret).ok());
        Self::with_provider_cipher(
            db,
            settings,
            graphql_settings,
            email,
            cipher,
            Duration::from_secs(300),
        )
    }

    fn with_provider_cipher(
        db: DbContext,
        settings: AuthSettings,
        graphql_settings: GraphqlSettings,
        email: Option<Box<dyn EmailService>>,
        provider_cipher: Option<ProviderCredentialCipher>,
        route_unavailable_duration: Duration,
    ) -> Self {
        let dictionaries =
            compallm_postgres::repository::dictionary::DictionaryRepository::new(db.clone())
                .expect("application dictionary connection must be committed");
        Self {
            providers: Default::default(),
            routers: Default::default(),
            facing_models: Default::default(),
            provider_cipher,
            provider_creation: OnceLock::new(),
            catalog: Default::default(),
            db: Box::new(db),
            storage: None,
            org_storage: None,
            org_profile: OnceLock::new(),
            s3: None,
            analytics: Box::new(compallm_postgres::repository::analytics::AnalyticsRepository),
            onboarding: Box::new(compallm_postgres::repository::onboarding::OnboardingRepository),
            analytics_service: OnceLock::new(),
            onboarding_service: OnceLock::new(),
            cleanup_cancellation: hero::cancellation::CancellationToken::current_or_new()
                .child_token(),
            passkey_repository: Box::new(compallm_postgres::repository::passkey::PasskeyRepository),
            passkeys: OnceLock::new(),
            users: Box::new(compallm_postgres::repository::user::UserRepository),
            user_preferences: Box::new(
                compallm_postgres::repository::preference::user::UserPreferenceRepository,
            ),
            user_preference_service: OnceLock::new(),
            organizations: Box::new(
                compallm_postgres::repository::organization::OrganizationRepository,
            ),
            invitations: Box::new(compallm_postgres::repository::invitation::InvitationRepository),
            sessions: Box::new(compallm_postgres::repository::session::SessionRepository),
            dictionaries: Box::new(dictionaries),
            email,
            mailing: None,
            mailing_email: OnceLock::new(),
            mailing_worker: OnceLock::new(),
            settings,
            graphql_settings,
            route_unavailable_duration,
            slatedb: Default::default(),
            graphql: OnceLock::new(),
            authentication: OnceLock::new(),
            auth: OnceLock::new(),
            invitation_service: OnceLock::new(),
            registration: OnceLock::new(),
            organization_creation: OnceLock::new(),
            organization_config: OnceLock::new(),
            rbac: OnceLock::new(),
            profile: OnceLock::new(),
        }
    }

    /// Supply an existing service before the container reaches its permanent address.
    /// All request projections then borrow this same instance.
    pub fn with_session_repository(mut self, repository: Box<dyn SessionRepository>) -> Self {
        self.sessions = repository;
        self
    }

    pub fn with_auth_service(mut self, auth: AuthService) -> Self {
        self.auth = OnceLock::from(Box::new(auth));
        self
    }

    pub fn initialize_services(&'static self) -> Result<(), AuthError> {
        self.provider_creation.get_or_init(|| {
            Box::new(compallm_core::integrated::CreationService::new(
                &self.providers,
            ))
        });
        self.analytics_service();
        self.onboarding_service();
        self.profile_service();
        self.org_profile_service();
        self.mailing_worker();
        self.user_preference_service();
        self.organization_config_service();
        if self.auth.get().is_some() {
            self.rbac_service();
            self.initialize_invitations();
            self.initialize_http()?;
            return Ok(());
        }
        let service = Box::new(
            AuthService::new(
                self.user_repository(),
                self.organization_repository(),
                self.session_repository(),
                &self.dictionaries,
                self.registration_service(),
                self.user_preference_service(),
                self.settings.jwt_secret.clone(),
                TokenLifetimes {
                    user: Duration::from_secs(self.settings.user_token_ttl_seconds),
                    refresh: Duration::from_secs(self.settings.refresh_token_ttl_seconds),
                },
                self.email_service(),
            )?
            .with_passkey_repository(self.passkey_repository.as_ref()),
        );
        // Concurrent initialization may build a second candidate, but only one
        // box is retained; all callers subsequently borrow that same service.
        let _ = self.auth.set(service);
        self.rbac_service();
        self.initialize_invitations();
        self.initialize_http()?;
        Ok(())
    }

    pub fn passkey_repository(
        &self,
    ) -> &Box<dyn compallm_core::persistent::passkey::PasskeyRepository> {
        &self.passkey_repository
    }

    pub fn passkey_service(
        &'static self,
    ) -> &'static compallm_core::authentication::passkey::PasskeyService {
        self.passkeys.get().expect("passkey service initialized")
    }

    fn initialize_http(&'static self) -> Result<(), AuthError> {
        if !self.graphql_settings.passkey_origin.is_empty()
            && self.graphql_settings.cookie_secure
            && !self.graphql_settings.passkey_origin.starts_with("https://")
        {
            return Err(AuthError::InvalidConfiguration);
        }
        if self.passkeys.get().is_none() {
            let service = compallm_core::authentication::passkey::PasskeyService::new(
                self.passkey_repository.as_ref(),
                self.auth_service(),
                self.settings.jwt_secret.clone(),
                &self.graphql_settings.passkey_rp_id,
                &self.graphql_settings.passkey_origin,
            )?;
            let _ = self.passkeys.set(Box::new(service));
        }
        let settings = &self.graphql_settings;
        if settings.max_body_bytes == 0
            || settings.max_depth == 0
            || settings.max_fields == 0
            || settings.max_tokens == 0
        {
            return Err(AuthError::InvalidConfiguration);
        }
        if self.authentication.get().is_none() {
            let authentication = AuthenticationMiddleware::optional(
                self.db_context(),
                self.auth_service(),
                AuthenticationSettings {
                    cookie_secure: settings.cookie_secure,
                    public_origin: settings.public_origin.clone(),
                },
            )?;
            let _ = self.authentication.set(authentication);
        }
        self.graphql.get_or_init(|| {
            build_schema(settings.max_depth, settings.max_fields, settings.max_tokens)
        });
        Ok(())
    }

    pub fn graphql_schema(&self) -> &ApplicationSchema {
        self.graphql
            .get()
            .expect("GraphQL schema must be initialized")
    }

    fn initialize_invitations(&'static self) {
        self.invitation_service.get_or_init(|| {
            Box::new(
                compallm_core::organization::invitation_service::InvitationService::new(
                    self.onboarding.as_ref(),
                    self.invitations.as_ref(),
                    self.organization_repository(),
                    self.user_repository(),
                    self.registration_service(),
                    self.user_preference_service(),
                    self.email_service(),
                    self.auth_service(),
                ),
            )
        });
    }

    pub fn invitation_service(
        &self,
    ) -> &compallm_core::organization::invitation_service::InvitationService {
        self.invitation_service
            .get()
            .expect("invitation service initialized")
    }

    pub fn invitation_settings(&self) -> AuthenticationSettings {
        AuthenticationSettings {
            cookie_secure: self.graphql_settings.cookie_secure,
            public_origin: self.graphql_settings.public_origin.clone(),
        }
    }

    pub fn router_config(
        &'static self,
        database: sea_orm::DatabaseConnection,
    ) -> std::io::Result<router::RouterConfig> {
        let key = compallm_core::authentication::LlmToken::verification_key(
            self.settings.jwt_secret.as_bytes(),
        )
        .map_err(std::io::Error::other)?;
        let SlateDbSettings {
            endpoint,
            password,
            wal_dir,
            wal_max_bytes,
        } = &self.slatedb;
        for (name, value) in [
            ("SLATEDB_ENDPOINT", endpoint),
            ("SLATEDB_PASSWORD", password),
        ] {
            if value.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("{name} is required"),
                ));
            }
        }
        let usage_log = router::usage::UsageLog::open(&router::usage::UsageLogConfig {
            endpoint,
            password: Some(password),
            directory: wal_dir,
            max_bytes: *wal_max_bytes,
        })?;
        router::RouterConfig::new(
            database,
            key,
            self.provider_cipher.as_ref(),
            self.route_unavailable_duration,
            usage_log,
        )
        .map_err(std::io::Error::other)
    }

    pub fn authentication(&self) -> &AuthenticationMiddleware {
        self.authentication
            .get()
            .expect("HTTP authentication must be initialized")
    }

    pub fn max_request_body_bytes(&self) -> usize {
        self.graphql_settings.max_body_bytes
    }

    pub fn db_context(&'static self) -> &'static DbContext {
        &self.db
    }

    pub fn user_repository(&'static self) -> &'static Box<dyn UserRepository> {
        &self.users
    }

    pub fn with_organization_repository(
        mut self,
        organizations: Box<dyn OrganizationRepository>,
    ) -> Self {
        self.organizations = organizations;
        self
    }

    pub fn with_onboarding_repository(
        mut self,
        repository: Box<dyn compallm_core::persistent::onboarding::OnboardingRepository>,
    ) -> Self {
        self.onboarding = repository;
        self
    }

    pub fn with_user_repository(mut self, users: Box<dyn UserRepository>) -> Self {
        self.users = users;
        self
    }

    pub fn with_user_storage_space(
        mut self,
        storage: Box<dyn compallm_core::persistent::storage::user_space::UserStorageSpace>,
    ) -> Self {
        self.storage = Some(storage);
        self
    }

    pub fn with_org_storage(
        mut self,
        storage: Box<dyn compallm_core::persistent::storage::org_space::OrganizationStorage>,
    ) -> Self {
        self.org_storage = Some(storage);
        self
    }

    pub fn user_space_storage(
        &self,
    ) -> Option<&dyn compallm_core::persistent::storage::user_space::UserStorageSpace> {
        self.storage.as_deref()
    }

    pub fn s3_storage(&self) -> Option<&std::sync::Arc<compallm_storage::S3Storage>> {
        self.s3.as_ref()
    }

    pub fn with_s3_storage(mut self, s3: std::sync::Arc<compallm_storage::S3Storage>) -> Self {
        self.storage = Some(Box::new(compallm_storage::S3UserSpace::new(s3.clone())));
        self.org_storage = Some(Box::new(compallm_storage::OrgStorage::new(s3.clone())));
        self.s3 = Some(s3);
        self
    }

    pub fn session_repository(&'static self) -> &'static Box<dyn SessionRepository> {
        &self.sessions
    }

    pub fn email_service(&'static self) -> Option<&'static Box<dyn EmailService>> {
        self.email.as_ref().or_else(|| {
            self.mailing_service()
                .map(|service| self.mailing_email.get_or_init(|| Box::new(service)))
        })
    }

    pub fn mailing_service(&'static self) -> Option<&'static compallm_mailing::MailingService> {
        self.mailing.as_deref()
    }

    pub fn mailing_worker(
        &'static self,
    ) -> Option<&'static crate::workers::mailing::MailingWorker> {
        self.mailing_service().map(|service| {
            self.mailing_worker
                .get_or_init(|| Box::new(crate::workers::mailing::MailingWorker::new(service)))
                .as_ref()
        })
    }

    pub fn auth_service(&self) -> &AuthService {
        self.auth.get().expect("Di services must be initialized")
    }

    pub fn user_preference_service(
        &'static self,
    ) -> &'static compallm_core::preference::UserPreferenceService {
        self.user_preference_service.get_or_init(|| {
            Box::new(compallm_core::preference::UserPreferenceService::new(
                &self.user_preferences,
            ))
        })
    }

    pub fn registration_service(&'static self) -> &'static RegistrationService {
        self.registration.get_or_init(|| {
            Box::new(RegistrationService::new(
                self.user_repository(),
                self.organization_creation_service(),
            ))
        })
    }

    pub fn organization_repository(&'static self) -> &'static Box<dyn OrganizationRepository> {
        &self.organizations
    }

    pub fn organization_creation_service(&'static self) -> &'static CreationService {
        self.organization_creation.get_or_init(|| {
            Box::new(CreationService::new(
                self.organization_repository(),
                self.onboarding.as_ref(),
            ))
        })
    }

    pub fn org_profile_service(
        &'static self,
    ) -> &'static compallm_core::organization::profile_service::ProfileService {
        self.org_profile.get_or_init(|| {
            Box::new(
                compallm_core::organization::profile_service::ProfileService::new(
                    self.organizations.as_ref(),
                    self.org_storage.as_deref(),
                ),
            )
        })
    }

    pub fn analytics_service(&'static self) -> &'static compallm_core::analytics::AnalyticsService {
        self.analytics_service.get_or_init(|| {
            Box::new(compallm_core::analytics::AnalyticsService::new(
                self.analytics.as_ref(),
            ))
        })
    }
    pub fn onboarding_service(
        &'static self,
    ) -> &'static compallm_core::onboarding::OnboardingService {
        self.onboarding_service.get_or_init(|| {
            Box::new(compallm_core::onboarding::OnboardingService::new(
                self.onboarding.as_ref(),
                self.users.as_ref(),
                self.organizations.as_ref(),
            ))
        })
    }
    pub fn profile_service(&'static self) -> &'static compallm_core::user::ProfileService {
        self.profile.get_or_init(|| {
            Box::new(compallm_core::user::ProfileService::new(
                self.users.as_ref(),
                self.storage.as_deref(),
            ))
        })
    }

    pub fn rbac_service(&'static self) -> &'static RbacService {
        self.rbac.get_or_init(|| {
            Box::new(RbacService::new(
                self.auth_service(),
                self.organization_repository(),
            ))
        })
    }

    pub fn organization_config_service(&'static self) -> &'static ConfigService {
        self.organization_config
            .get_or_init(|| Box::new(ConfigService::new(self.organization_repository())))
    }
}

/// Juniper borrows the initialized service from the application's sole DI container.
impl juniper::FromContext<Di> for AuthService {
    fn from(di: &Di) -> &Self {
        di.auth_service()
    }
}

impl juniper::FromContext<Di> for RbacService {
    fn from(di: &Di) -> &Self {
        di.rbac.get().expect("RBAC service must be initialized")
    }
}

impl juniper::FromContext<Di> for Box<dyn OrganizationRepository> {
    fn from(di: &Di) -> &Self {
        &di.organizations
    }
}

impl juniper::FromContext<Di> for compallm_core::preference::UserPreferenceService {
    fn from(di: &Di) -> &Self {
        di.user_preference_service
            .get()
            .expect("preference service must be initialized")
    }
}
impl juniper::FromContext<Di>
    for Box<dyn compallm_core::persistent::preference::user::UserPreferenceRepository>
{
    fn from(di: &Di) -> &Self {
        &di.user_preferences
    }
}

impl juniper::FromContext<Di> for DbContext {
    fn from(di: &Di) -> &Self {
        &di.db
    }
}

impl juniper::FromContext<Di> for Option<std::sync::Arc<compallm_storage::S3Storage>> {
    fn from(di: &Di) -> &Self {
        &di.s3
    }
}

impl juniper::FromContext<Di> for compallm_core::user::ProfileService {
    fn from(di: &Di) -> &Self {
        di.profile.get().expect("profile service initialized")
    }
}
impl juniper::FromContext<Di> for Box<dyn UserRepository> {
    fn from(di: &Di) -> &Self {
        &di.users
    }
}

impl juniper::FromContext<Di> for compallm_core::organization::profile_service::ProfileService {
    fn from(di: &Di) -> &Self {
        di.org_profile
            .get()
            .expect("organization profile initialized")
    }
}

impl juniper::FromContext<Di>
    for Box<dyn compallm_core::persistent::invitation::InvitationRepository>
{
    fn from(di: &Di) -> &Self {
        &di.invitations
    }
}

impl juniper::FromContext<Di>
    for compallm_core::organization::invitation_service::InvitationService
{
    fn from(di: &Di) -> &Self {
        di.invitation_service()
    }
}

impl juniper::FromContext<Di> for compallm_core::analytics::AnalyticsService {
    fn from(di: &Di) -> &Self {
        di.analytics_service.get().expect("analytics initialized")
    }
}

impl juniper::FromContext<Di> for compallm_core::onboarding::OnboardingService {
    fn from(di: &Di) -> &Self {
        di.onboarding_service.get().expect("onboarding initialized")
    }
}

impl juniper::FromContext<Di>
    for Box<dyn compallm_core::persistent::analytics::AnalyticsRepository>
{
    fn from(di: &Di) -> &Self {
        &di.analytics
    }
}

impl juniper::FromContext<Di>
    for Box<dyn compallm_core::persistent::onboarding::OnboardingRepository>
{
    fn from(di: &Di) -> &Self {
        &di.onboarding
    }
}

impl juniper::FromContext<Di> for compallm_core::authentication::passkey::PasskeyService {
    fn from(di: &Di) -> &Self {
        di.passkeys.get().expect("passkey service initialized")
    }
}
impl juniper::FromContext<Di> for Box<dyn compallm_core::persistent::passkey::PasskeyRepository> {
    fn from(di: &Di) -> &Self {
        &di.passkey_repository
    }
}

impl juniper::FromContext<Di> for Box<dyn SessionRepository> {
    fn from(di: &Di) -> &Self {
        &di.sessions
    }
}

impl juniper::FromContext<Di> for compallm_postgres::catalog::repository::CatalogRepository {
    fn from(context: &Di) -> &Self {
        &context.catalog
    }
}

impl juniper::FromContext<Di> for compallm_core::integrated::CreationService<'static> {
    fn from(context: &Di) -> &Self {
        context
            .provider_creation
            .get()
            .expect("provider creation initialized")
    }
}
impl juniper::FromContext<Di> for Option<compallm_core::integrated::ProviderCredentialCipher> {
    fn from(context: &Di) -> &Self {
        &context.provider_cipher
    }
}
impl juniper::FromContext<Di>
    for compallm_postgres::repository::integrated_provider::IntegratedProviderRepository
{
    fn from(context: &Di) -> &Self {
        &context.providers
    }
}

impl juniper::FromContext<Di> for compallm_postgres::repository::router::RouterRepository {
    fn from(context: &Di) -> &Self {
        &context.routers
    }
}

impl juniper::FromContext<Di>
    for compallm_postgres::repository::facing_model::FacingModelRepository
{
    fn from(context: &Di) -> &Self {
        &context.facing_models
    }
}

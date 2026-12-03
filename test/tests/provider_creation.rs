#[path = "support/permission.rs"]
mod permission_fixture;
use compallm_core::authorization::policy::Action;

fn permission() -> compallm_core::authorization::MemberPermission {
    permission_fixture::permission(84, &[Action::ProviderCreate, Action::ProviderModelCreate])
}

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use compallm_core::{
    persistent::{
        DbContext,
        provider::{ProviderRepository, ProviderRepositoryError},
    },
    provider::{
        CapabilitySupport, CreationService, Protocol, Provider, ProviderApiKey,
        ProviderCreationError, ProviderCredentialCipher, ProviderModel, ServiceKind, Thinking,
        ThinkingBudget,
    },
};
use compallm_postgres::postgres_connection::PostgresConnection;
use sea_orm::DbBackend;
use sea_orm::MockDatabase;
use serde_json::json;

fn provider(name: &str) -> Provider {
    let connection = serde_json::from_value(json!({
        "baseUrl": "https://provider.example/v1", "timeoutMs": 30000,
        "authentication":{"type":"api_key","configuration":{"placement":{"apiKeyHeader":{"name":"Authorization","prefix":"Bearer "}},"requiredInputs":[]}},"endpoint":{"mode":"fixed","urlTemplate":null,"requiredInputs":[]}
    }))
    .unwrap();
    let mut provider = Provider::new(84, name.into(), connection, credential());
    let model_connection = serde_json::from_value(json!({
        "baseUrl": "https://model.example/v2", "timeoutMs": 10000,
        "authentication":{"type":"api_key","configuration":{"placement":{"apiKeyQuery":"key"},"requiredInputs":[]}},
        "endpoint":{"mode":"fixed","urlTemplate":null,"requiredInputs":[]}
    })).unwrap();
    let mut model = ProviderModel::new(
        " vendor/model.v1 ".into(),
        ServiceKind::Llm,
        Protocol::Openai,
        model_connection,
    );
    use compallm_core::provider::{
        CachePricing, CapabilityPricing, CapabilityRates, CapabilityTokenRate,
        CapabilityUsagePricing, Rate, TextCapabilities,
    };
    let pricing = |amount: &str, cache| {
        Some(CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(
            CapabilityRates::Token(CapabilityTokenRate {
                rate: Rate {
                    amount: Some(amount.parse().unwrap()),
                    currency: Some("USD".into()),
                    quantity: Some(1_000_000),
                },
                cache,
            }),
        )))
    };
    model.text = TextCapabilities {
        input: CapabilitySupport::supported(
            Default::default(),
            pricing("1.12345678", Some(CachePricing::Included)),
        ),
        output: CapabilitySupport::supported(Default::default(), pricing("2", None)),
    };
    provider.models.push(model);
    provider
}

fn credential() -> ProviderApiKey {
    static KEY: std::sync::OnceLock<ProviderApiKey> = std::sync::OnceLock::new();
    KEY.get_or_init(|| ProviderApiKey::new("upstream-api-key", &cipher()).unwrap())
        .clone()
}

fn cipher() -> ProviderCredentialCipher {
    ProviderCredentialCipher::new("test-provider-credential-secret-at-least-32-bytes").unwrap()
}

#[derive(Default)]
struct RecordingRepository(Mutex<Vec<Provider>>, Option<usize>);

#[async_trait::async_trait]
impl ProviderRepository for RecordingRepository {
    async fn insert(&self, provider: Provider) -> Result<Provider, ProviderRepositoryError> {
        DbContext::current().unwrap();
        let mut inserted = self.0.lock().unwrap();
        if self.1 == Some(inserted.len()) {
            return Err(ProviderRepositoryError::NameAlreadyExists);
        }
        inserted.push(provider.clone());
        Ok(provider)
    }
    async fn find_all(&self, _: u64, _: u64) -> Result<Vec<Provider>, ProviderRepositoryError> {
        panic!("creation must not list providers")
    }
    async fn update(&self, _: Provider) -> Result<Provider, ProviderRepositoryError> {
        panic!("creation must not update providers")
    }
    async fn delete(&self, _: u64, _: u64) -> Result<Provider, ProviderRepositoryError> {
        panic!("creation must not delete providers")
    }
}

fn context() -> (Arc<sea_orm::DatabaseConnection>, DbContext) {
    let db = Arc::new(MockDatabase::new(DbBackend::Postgres).into_connection());
    let context = DbContext::new(Arc::new(PostgresConnection::new(db.clone())));
    (db, context)
}

#[tokio::test]
async fn stored_name_conflict_rolls_back_the_batch_and_keeps_the_domain_error() {
    compallm_postgres::init_id_generator("provider-creation-tests").unwrap();
    let (db, context) = context();
    let repository = RecordingRepository(Mutex::new(Vec::new()), Some(1));
    let permission = permission();
    let service = CreationService::new(&repository);
    let result = context
        .scope(service.create_many(
            &permission,
            vec![provider("First"), provider("Conflicting")],
        ))
        .await;
    assert!(matches!(
        result,
        Err(ProviderCreationError::NameAlreadyExists)
    ));
    let sql = format!("{:?}", db.as_ref().clone().into_transaction_log());
    assert!(sql.contains("ROLLBACK"));
    assert!(!sql.contains("COMMIT"));
}

#[tokio::test]
async fn creates_batch_in_order_with_fresh_ids_and_parent_ownership() {
    compallm_postgres::init_id_generator("provider-creation-tests").unwrap();
    let (db, context) = context();
    let repository = RecordingRepository::default();
    let permission = permission();
    let service = CreationService::new(&repository);
    let mut first = provider(" Primary ");
    let mut disabled = first.models[0].clone();
    disabled.name = "disabled.model".into();
    disabled.enabled = false;
    first.models.push(disabled);
    let expected_model = first.models[0].clone();
    let created = context
        .scope(service.create_many(&permission, vec![first, provider("primary")]))
        .await
        .unwrap();
    assert_eq!(
        created.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Primary", "primary"]
    );
    let mut ids = HashSet::new();
    for provider in &created {
        assert!(ids.insert(provider.id()));
        assert_ne!(provider.id(), 7);
        assert_eq!(provider.organization_id(), 84);
        for model in &provider.models {
            assert!(ids.insert(model.id()));
            assert_ne!(model.id(), 8);
            assert_eq!(model.organization_id(), 84);
            assert_eq!(model.provider_id(), provider.id());
        }
    }
    assert_eq!(created[0].models[0].name, "vendor/model.v1");
    assert_eq!(created[0].models[0].connection, expected_model.connection);
    assert_eq!(created[0].models[0].text, expected_model.text);
    assert!(!created[0].models[1].enabled);
    assert!(!format!("{created:?}").contains("upstream-api-key"));
    assert!(!format!("{created:?}").contains(&String::from(credential())));
    assert_eq!(
        created[0].api_key.read(&cipher()).unwrap(),
        "upstream-api-key"
    );
    let transactions = db.as_ref().clone().into_transaction_log();
    assert_eq!(transactions.len(), 1);
    assert!(format!("{transactions:?}").contains("COMMIT"));
}

#[tokio::test]
async fn rejects_invalid_batch_before_any_writes_or_transaction() {
    let (db, context) = context();
    let repository = RecordingRepository::default();
    let permission = permission();
    let service = CreationService::new(&repository);
    assert!(matches!(
        context
            .scope(service.create_many(&permission, vec![]))
            .await,
        Err(ProviderCreationError::InvalidInput(_))
    ));
    assert!(matches!(
        context
            .scope(service.create_many(&permission, vec![provider("Same"), provider(" Same "),]))
            .await,
        Err(ProviderCreationError::NameAlreadyExists)
    ));
    let other = provider("Other");
    let mut draft = Provider::new(999, other.name, other.connection, other.api_key);
    draft.models = other.models;
    assert!(matches!(
        context
            .scope(service.create_many(&permission, vec![provider("First"), draft,]))
            .await,
        Err(ProviderCreationError::InvalidInput(_))
    ));
    let mut invalid = provider("Invalid");
    invalid.models.clear();
    assert!(matches!(
        context
            .scope(service.create_many(&permission, vec![provider("First"), invalid,]))
            .await,
        Err(ProviderCreationError::InvalidInput(_))
    ));
    assert!(repository.0.lock().unwrap().is_empty());
    assert!(db.as_ref().clone().into_transaction_log().is_empty());
}

#[tokio::test]
async fn rejects_invalid_entities_without_exposing_submitted_values() {
    let (db, context) = context();
    let repository = RecordingRepository::default();
    let permission = permission();
    let service = CreationService::new(&repository);
    let mutations: Vec<fn(&mut Provider)> = vec![
        |p| p.name = "  ".into(),
        |p| p.connection.base_url = Some("https://user:secret@example.test".into()),
        |p| p.connection.timeout_ms = Some(0),
        |p| {
            p.headers
                .insert("bad header".into(), "submitted-secret".into());
        },
        |p| {
            p.headers.insert("X-Name".into(), "a".into());
            p.headers.insert("x-name".into(), "b".into());
        },
        |p| p.models[0].enabled = false,
        |p| {
            let duplicate = p.models[0].clone();
            p.models.push(duplicate);
        },
        |p| p.models[0].protocol = Protocol::Xai,
        |p| p.models[0].connection.base_url = Some("".into()),
        |p| {
            p.models[0].tools.calling = CapabilitySupport::supported(
                compallm_core::provider::ToolCallingCapability { max_tools: Some(0) },
                None,
            )
        },
        |p| p.models[0].limits.context_tokens = Some(0),
        |p| {
            p.models[0].text.output = CapabilitySupport::supported(
                compallm_core::provider::TextGeneration {
                    max_tokens: None,
                    thinking: CapabilitySupport::supported(
                        Thinking {
                            effort_mapping: Default::default(),
                            default_effort: Some(compallm_core::provider::EffortLevel::Low),
                            budget: None,
                        },
                        None,
                    ),
                },
                None,
            )
        },
        |p| {
            p.models[0].text.output = CapabilitySupport::supported(
                compallm_core::provider::TextGeneration {
                    max_tokens: None,
                    thinking: CapabilitySupport::supported(
                        Thinking {
                            effort_mapping: Default::default(),
                            default_effort: None,
                            budget: Some(ThinkingBudget {
                                min_tokens: Some(300),
                                max_tokens: 200,
                            }),
                        },
                        None,
                    ),
                },
                None,
            )
        },
        |p| {
            p.models[0].billing = Some(
                serde_json::from_value(
                    json!({"request":{"rate":{"amount":"-1","currency":"USD","quantity":1}}}),
                )
                .unwrap(),
            )
        },
    ];
    for (index, mutate) in mutations.iter().enumerate() {
        let mut input = provider("Primary");
        mutate(&mut input);
        let error = context
            .scope(service.create(&permission, input))
            .await
            .unwrap_err();
        assert!(
            matches!(error, ProviderCreationError::InvalidInput(_)),
            "case {index}: {error}"
        );
        assert!(!format!("{error:?}").contains("submitted-secret"));
        assert!(!format!("{error:?}").contains("user:secret"));
    }
    assert!(repository.0.lock().unwrap().is_empty());
    assert!(db.as_ref().clone().into_transaction_log().is_empty());
}

#[tokio::test]
async fn permission_denials_reject_the_entire_batch_before_any_persistence() {
    use compallm_core::authorization::MemberPermissionError;
    compallm_postgres::init_id_generator("provider-permission-tests").unwrap();
    for permission in [
        permission_fixture::permission(84, &[]),
        permission_fixture::permission(84, &[Action::ProviderCreate]),
        permission_fixture::permission(85, &[Action::ProviderCreate, Action::ProviderModelCreate]),
    ] {
        let (_, context) = context();
        let repository = RecordingRepository::default();
        let service = CreationService::new(&repository);
        let result = context
            .scope(service.create_many(&permission, vec![provider("First"), provider("Second")]))
            .await;
        assert!(matches!(
            result,
            Err(ProviderCreationError::Permission(
                MemberPermissionError::Denied
            ))
        ));
        assert!(repository.0.lock().unwrap().is_empty());
    }
}

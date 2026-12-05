use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use compallm_core::{
    catalog::configuration::{
        ApiKeyAuthentication, ApiKeyConfiguration, ApiKeyHeader, Authentication, Connection,
        CustomAuthentication, EndpointMode, EndpointRequirements, OAuthAuthentication,
        Protocol as ConnectionProtocol,
    },
    catalog::{
        ActiveRule, AuthenticationKind, AuthenticationPatch, Catalog, ConnectionPatch,
        DefaultFields, DefaultSource, Limit, LimitKind, Operation, PlacementKind, Price, Protocol,
        ProviderPatch, Rate, Reference, Rule, Section, SourceReference, set_fields,
    },
};
use sea_orm::{
    ActiveEnum, ActiveModelTrait, ConnectionTrait, DbErr, EntityTrait, Set, prelude::BigDecimal,
};
use serde_json::{Value, json};

use super::entities::{
    Capability, CatalogId, FallbackSourceKind, capability, default_source, model, price_book,
    provider, rate, rule, source,
};

pub(crate) struct CatalogSeed {
    sources: Vec<source::ActiveModel>,
    providers: Vec<provider::ActiveModel>,
    models: Vec<model::ActiveModel>,
    capabilities: Vec<capability::ActiveModel>,
    books: Vec<price_book::ActiveModel>,
    rates: Vec<rate::ActiveModel>,
    rules: Vec<rule::ActiveModel>,
    defaults: Vec<default_source::ActiveModel>,
    next: u64,
    source_urls: BTreeMap<String, u64>,
}

impl CatalogSeed {
    pub(crate) async fn insert(self, db: &impl ConnectionTrait) -> Result<(), DbErr> {
        insert_batches(db, self.sources).await?;
        insert_batches(db, self.books).await?;
        insert_batches(db, self.providers).await?;
        insert_batches(db, self.models).await?;
        insert_batches(db, self.capabilities).await?;
        insert_batches(db, self.rates).await?;
        insert_batches(db, self.rules).await?;
        insert_batches(db, self.defaults).await?;
        Ok(())
    }
}

async fn insert_batches<A: ActiveModelTrait>(
    db: &impl ConnectionTrait,
    rows: Vec<A>,
) -> Result<(), DbErr> {
    const ROWS_PER_INSERT: usize = 512;
    let mut rows = rows.into_iter();
    while rows.len() != 0 {
        A::Entity::insert_many(rows.by_ref().take(ROWS_PER_INSERT))
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

impl TryFrom<(Catalog, &str)> for CatalogSeed {
    type Error = DbErr;

    fn try_from((catalog, source_code): (Catalog, &str)) -> Result<Self, Self::Error> {
        Self::from_catalog(catalog, source_code)
            .map_err(|error| DbErr::Custom(format!("{error:#}")))
    }
}

impl CatalogSeed {
    fn from_catalog(catalog: Catalog, source_code: &str) -> Result<Self> {
        let mut rows = Self {
            sources: Vec::new(),
            providers: Vec::with_capacity(catalog.providers().len()),
            models: Vec::with_capacity(catalog.models().len()),
            capabilities: Vec::new(),
            books: Vec::new(),
            rates: Vec::new(),
            rules: Vec::new(),
            defaults: Vec::new(),
            next: 1_000_000_000,
            source_urls: BTreeMap::new(),
        };
        let source = rows.add_source(
            source_code,
            json!({"references": [{"code": source_code, "id": ""}]}),
        );
        let provider_ids = catalog
            .providers()
            .keys()
            .map(|reference| (reference, rows.next_id()))
            .collect::<BTreeMap<_, _>>();
        let model_ids = catalog
            .models()
            .keys()
            .map(|reference| (reference, rows.next_id()))
            .collect::<BTreeMap<_, _>>();
        let listed = catalog
            .providers()
            .values()
            .filter_map(|provider| provider.set.models.as_ref())
            .flat_map(BTreeMap::values)
            .collect::<BTreeSet<_>>();

        for (reference, provider) in catalog.providers() {
            let provider_id = provider_ids[reference];
            let authored = provider.authored();
            let use_id = authored.base.as_ref().map(|base| provider_ids[base]);
            let definition = authored
                .base
                .as_ref()
                .map(|_| authored.authored_changes())
                .transpose()?;
            let name = provider.metadata.name();
            let auth = provider
                .set
                .authentication
                .as_ref()
                .and_then(authentication);
            let base = connection(provider.set.connection.as_ref(), auth.clone());
            let mut stored_connection = serde_json::to_value(base)?;
            if let Some(config) = &provider.set.connection {
                if let Some(protocol) = config.protocol {
                    stored_connection["protocol"] = json!(protocol);
                }
                if let Some(parameters) = &config.parameters {
                    stored_connection["parameters"] = json!(parameters);
                }
            }
            rows.providers.push(provider::ActiveModel {
                id: Set(id(provider_id)),
                resource_id: Set(BigDecimal::from(provider.metadata.id())),
                namespace: Set(provider.metadata.namespace().to_owned()),
                resource_key: Set(name.to_owned()),
                revision: Set(BigDecimal::from(provider.metadata.revision())),
                set_fields: Set(set_fields(&provider.set)?),
                use_id: Set(use_id.map(BigDecimal::from)),
                definition: Set(definition),
                name: Set(name.to_owned()),
                logo_url: Set(provider.set.logo_url.clone()),
                connection: Set(stored_connection),
                config_url: Set(provider
                    .set
                    .config_url
                    .as_ref()
                    .and_then(compallm_core::catalog::ConfigUrl::url)
                    .map(str::to_owned)),
                headers: Set(json!(
                    provider.set.headers.as_ref().cloned().unwrap_or_default()
                )),
                authentication_options: Set(json!(auth.into_iter().collect::<Vec<_>>())),
                source_id: Set(Some(BigDecimal::from(source))),
                ..Default::default()
            });
            for (name, rule) in &provider.rules {
                if let Rule::Active(rule) = rule {
                    rows.rule(
                        Owner::Provider(provider_id),
                        name,
                        rule,
                        serde_json::to_value(&rule.set)?,
                        None,
                    )?;
                }
            }
            rows.default_sources(
                Owner::Provider(provider_id),
                &provider.fallback,
                &provider_ids,
            )?;
        }

        for (reference, model) in catalog.models() {
            let model_id = model_ids[reference];
            let authored = model.authored();
            let use_id = authored.base.as_ref().map(|base| model_ids[base]);
            let definition = authored
                .base
                .as_ref()
                .map(|_| authored.authored_changes())
                .transpose()?;
            let patch = &model.set;
            let provider_ref = patch
                .provider
                .as_ref()
                .context("model without a provider")?;
            let provider_id = provider_ids[provider_ref];
            let provider = &catalog.providers()[provider_ref].set;
            let book = patch
                .price
                .as_ref()
                .map(|price| rows.price_book(&reference.to_string(), price, source))
                .transpose()?;
            let limits = patch.limits.as_ref().cloned().unwrap_or_default();
            let operations = patch.operations.as_deref().unwrap_or_default();
            let mut fields = set_fields(patch)?;
            explicit_limit_states(&limits, &mut fields);
            let request = patch.request.as_ref();
            rows.models.push(model::ActiveModel {
                id: Set(id(model_id)),
                provider_id: Set(BigDecimal::from(provider_id)),
                resource_id: Set(BigDecimal::from(model.metadata.id())),
                namespace: Set(model.metadata.namespace().to_owned()),
                resource_key: Set(model.metadata.name().to_owned()),
                revision: Set(BigDecimal::from(model.metadata.revision())),
                set_fields: Set(fields),
                use_id: Set(use_id.map(BigDecimal::from)),
                definition: Set(definition),
                upstream_model_id: Set(patch
                    .model
                    .clone()
                    .context("model without an upstream identifier")?),
                service_kind: Set(service_kind(operations).map(enum_value).transpose()?),
                listed: Set(listed.contains(reference)),
                operations: Set(Some(
                    operations
                        .iter()
                        .map(|operation| enum_value(operation.as_str()))
                        .collect::<Result<Vec<_>, _>>()?,
                )),
                schedules: Set(patch
                    .schedule
                    .as_ref()
                    .map(serde_json::to_value)
                    .transpose()?),
                reported_cost_adapter: Set(patch
                    .reported_cost
                    .as_ref()
                    .map(|value| value.adapter.clone())),
                connections: Set(serde_json::to_value(connections(provider, operations))?),
                headers: Set(json!(
                    request
                        .and_then(|value| value.headers.as_ref())
                        .cloned()
                        .unwrap_or_default()
                )),
                body_defaults: Set(json!(
                    request
                        .and_then(|value| value.body.as_ref())
                        .cloned()
                        .unwrap_or_default()
                )),
                request_parameters: Set(request
                    .and_then(|request| request.parameters.as_ref())
                    .map(serde_json::to_value)
                    .transpose()?
                    .unwrap_or_else(|| json!({}))),
                price_book_id: Set(book.map(BigDecimal::from)),
                source_id: Set(Some(BigDecimal::from(source))),
                ..Default::default()
            });
            rows.capabilities
                .extend(capability_rows(model_id, patch, &limits)?);
            for (name, rule) in &model.rules {
                if let Rule::Active(rule) = rule {
                    let mut action = serde_json::to_value(&rule.set)?;
                    if let Some(action) = action.as_object_mut() {
                        action.remove("price");
                    }
                    let book = rule
                        .set
                        .price
                        .as_ref()
                        .map(|price| rows.price_book(&format!("{reference}/{name}"), price, source))
                        .transpose()?;
                    rows.rule(Owner::Model(model_id), name, rule, action, book)?;
                }
            }
            rows.default_sources(Owner::Model(model_id), &model.fallback, &model_ids)?;
        }
        Ok(rows)
    }
}

fn id(id: u64) -> CatalogId {
    CatalogId(BigDecimal::from(id))
}

fn enum_value<E: ActiveEnum<Value = String>>(value: &str) -> Result<E, DbErr> {
    E::try_from_value(&value.to_owned())
}

fn decimal(value: compallm_core::catalog::ExactDecimal) -> Result<BigDecimal> {
    Ok(value.to_string().parse()?)
}

fn capability_rows(
    model_id: u64,
    patch: &compallm_core::catalog::ModelPatch,
    limits: &compallm_core::catalog::LimitsPatch,
) -> Result<Vec<capability::ActiveModel>> {
    let mut rows = Vec::new();
    if let Some(capabilities) = &patch.capabilities {
        for (name, fields) in capabilities {
            let capability: Capability = enum_value(name.as_str())?;
            let mut configuration = fields.clone();
            let min_thinking_tokens = configuration
                .remove("minBudgetTokens")
                .and_then(|value| value.as_i64());
            let max_thinking_tokens = configuration
                .remove("maxThinkingTokenBudget")
                .and_then(|value| value.as_i64());
            rows.push(capability::ActiveModel {
                model_id: Set(id(model_id)),
                capability: Set(capability),
                configuration: Set(json!(configuration)),
                min_thinking_tokens: Set(min_thinking_tokens),
                max_thinking_tokens: Set(max_thinking_tokens),
                ..Default::default()
            });
        }
    }
    super::write::set_capability_limits(
        &mut rows,
        id(model_id),
        &compallm_core::catalog::configuration::ModelLimits {
            context_tokens: limits.context.and_then(Limit::numeric),
            max_input_tokens: limits.input.and_then(Limit::numeric),
            max_output_tokens: limits.output.and_then(Limit::numeric),
            min_output_tokens: limits.output_min.and_then(Limit::numeric),
        },
    );
    Ok(rows)
}

fn explicit_limit_states(limits: &compallm_core::catalog::LimitsPatch, fields: &mut Vec<String>) {
    for (path, limit) in [
        ("limits.context", limits.context),
        ("limits.input", limits.input),
        ("limits.output", limits.output),
        ("limits.outputMin", limits.output_min),
    ] {
        if let Some(Limit::Unspecified(LimitKind::Disabled)) = limit {
            fields.push(format!("{path}.disabled"));
        }
    }
}

#[derive(Clone, Copy)]
enum Owner {
    Provider(u64),
    Model(u64),
}

impl Owner {
    fn ids(self) -> [Option<u64>; 2] {
        match self {
            Self::Provider(id) => [Some(id), None],
            Self::Model(id) => [None, Some(id)],
        }
    }
}

impl CatalogSeed {
    fn next_id(&mut self) -> u64 {
        let next = self.next;
        self.next += 1;
        next
    }

    fn ensure_source(&mut self, url: &str) -> u64 {
        if let Some(&source) = self.source_urls.get(url) {
            return source;
        }
        self.add_source(
            url,
            json!({"references": [{"kind": "documentation", "url": url, "status": "imported"}]}),
        )
    }

    fn add_source(&mut self, name: &str, details: Value) -> u64 {
        let source = self.next_id();
        self.source_urls.insert(name.to_owned(), source);
        self.sources.push(source::ActiveModel {
            id: Set(id(source)),
            name: Set(name.to_owned()),
            details: Set(details),
            ..Default::default()
        });
        source
    }

    fn price_book(&mut self, name: &str, price: &Price, source: u64) -> Result<u64> {
        let book = self.next_id();
        self.books.push(price_book::ActiveModel {
            id: Set(id(book)),
            name: Set(name.to_owned()),
            explicit_unknown: Set(matches!(price, Price::Unknown(_))),
            source_id: Set(Some(BigDecimal::from(source))),
            ..Default::default()
        });
        if let Price::Rates(rates) = price {
            for (&meter, rate) in rates {
                let mut row = rate::Model {
                    id: id(self.next_id()),
                    price_book_id: BigDecimal::from(book),
                    meter: enum_value(meter.as_str())?,
                    amount: None,
                    per_quantity: None,
                    unit: enum_value(meter.unit().as_str())?,
                    currency: None,
                    estimate: false,
                    source_id: Some(BigDecimal::from(source)),
                    note: None,
                };
                if let Rate::Metered(rate) = rate {
                    row.amount = Some(decimal(rate.amount)?);
                    row.per_quantity = Some(decimal(rate.per.quantity)?);
                    row.currency = Some(enum_value(rate.currency.as_str())?);
                    row.estimate = rate.estimate;
                    if let Some(url) = &rate.source {
                        row.source_id = Some(BigDecimal::from(self.ensure_source(url)));
                    }
                    row.note = rate.note.clone();
                }
                self.rates.push(row.into());
            }
        }
        Ok(book)
    }

    fn rule<T>(
        &mut self,
        owner: Owner,
        name: &str,
        definition: &ActiveRule<T>,
        changes: Value,
        book: Option<u64>,
    ) -> Result<()> {
        let rule = self.next_id();
        let [provider, model] = owner.ids();
        let remove_price_rates = definition
            .remove_price_rates
            .iter()
            .map(|meter| enum_value(meter.as_str()))
            .collect::<Result<Vec<_>, _>>()?;
        self.rules.push(rule::ActiveModel {
            id: Set(id(rule)),
            catalog_provider_id: Set(provider.map(BigDecimal::from)),
            catalog_model_id: Set(model.map(BigDecimal::from)),
            name: Set(name.to_owned()),
            priority: Set(definition.priority),
            when_cel: Set(definition.when.clone()),
            then_changes: Set(changes),
            then_price_book_id: Set(book.map(BigDecimal::from)),
            remove_price_rates: Set(remove_price_rates),
            ..Default::default()
        });
        Ok(())
    }

    fn default_sources(
        &mut self,
        owner: Owner,
        sections: &BTreeMap<Section, Vec<DefaultSource>>,
        references: &BTreeMap<&Reference, u64>,
    ) -> Result<()> {
        let [provider, model] = owner.ids();
        for (&section, sources) in sections {
            for (position, source) in sources.iter().enumerate() {
                let (kind, provider_source, model_source) = match &source.source {
                    SourceReference::Provider(_) => {
                        (FallbackSourceKind::ProviderMetadata, None, None)
                    }
                    SourceReference::Definition(reference) => {
                        let referenced = references
                            .get(reference)
                            .copied()
                            .context("unknown definition source")?;
                        match owner {
                            Owner::Provider(_) => {
                                (FallbackSourceKind::Definition, Some(referenced), None)
                            }
                            Owner::Model(_) => {
                                (FallbackSourceKind::Definition, None, Some(referenced))
                            }
                        }
                    }
                };
                let (fields, source_fields) = match &source.fields {
                    DefaultFields::Same(fields) => (fields.clone(), None),
                    DefaultFields::Map(fields) => (
                        fields.keys().cloned().collect(),
                        Some(fields.values().cloned().collect::<Vec<_>>()),
                    ),
                };
                let default_id = self.next_id();
                self.defaults.push(default_source::ActiveModel {
                    id: Set(id(default_id)),
                    catalog_provider_id: Set(provider.map(BigDecimal::from)),
                    catalog_model_id: Set(model.map(BigDecimal::from)),
                    section: Set(enum_value(section.as_str())?),
                    position: Set(i32::try_from(position)?),
                    kind: Set(kind),
                    source_catalog_provider_id: Set(provider_source.map(BigDecimal::from)),
                    source_catalog_model_id: Set(model_source.map(BigDecimal::from)),
                    fields: Set(Some(fields)),
                    source_fields: Set(source_fields),
                    adapter: Set(source.adapter.clone()),
                    max_age_seconds: Set(source.max_age_seconds.map(i32::try_from).transpose()?),
                    estimate: Set(source.estimate),
                    ..Default::default()
                });
            }
        }
        Ok(())
    }
}

fn authentication(patch: &AuthenticationPatch) -> Option<Authentication> {
    let placement = patch.placement.as_ref().map(|value| match value.kind {
        PlacementKind::Header => ApiKeyAuthentication::Header {
            api_key_header: ApiKeyHeader {
                name: value.name.clone(),
                prefix: value.prefix.clone(),
            },
        },
        PlacementKind::Query => ApiKeyAuthentication::Query {
            api_key_query: value.name.clone(),
        },
    });
    match patch.kind {
        None => None,
        Some(AuthenticationKind::ApiKey) => Some(Authentication::ApiKey(ApiKeyConfiguration {
            placement,
            required_inputs: Vec::new(),
        })),
        Some(AuthenticationKind::OAuth) => Some(Authentication::OAuth(OAuthAuthentication {
            flow: patch.flow,
            authorization_url: patch.authorization_url.clone(),
            token_url: patch.token_url.clone(),
            device_authorization_url: None,
            scopes: patch.scopes.clone().unwrap_or_default(),
            token_placement: placement,
            required_inputs: Vec::new(),
        })),
        Some(AuthenticationKind::None) => Some(Authentication::None),
        Some(AuthenticationKind::Adapter) => Some(Authentication::Custom(CustomAuthentication {
            adapter: patch.name.clone(),
            parameters: BTreeMap::new(),
            required_inputs: Vec::new(),
        })),
    }
}

fn connection(
    patch: Option<&ConnectionPatch>,
    authentication: Option<Authentication>,
) -> Connection {
    let base_url = patch.and_then(|config| config.base_url.clone());
    Connection {
        endpoint: EndpointRequirements {
            mode: if base_url.is_some() {
                EndpointMode::Fixed
            } else {
                EndpointMode::Unknown
            },
            url_template: None,
            required_inputs: Vec::new(),
        },
        base_url,
        path: None,
        timeout_ms: patch.and_then(|config| config.timeout_ms),
        query: BTreeMap::new(),
        authentication,
    }
}

fn connections(
    provider: &ProviderPatch,
    operations: &[Operation],
) -> BTreeMap<ConnectionProtocol, Connection> {
    let mut connections = BTreeMap::new();
    let config = provider.connection.as_ref();
    let Some(protocol) = config.and_then(|connection| connection.protocol) else {
        return connections;
    };
    let base = connection(
        config,
        provider.authentication.as_ref().and_then(authentication),
    );
    for operation in operations {
        let (protocol, path) = match (protocol, operation) {
            (Protocol::Openai, Operation::Chat) => {
                (ConnectionProtocol::Openai, "/chat/completions")
            }
            (Protocol::Openai, Operation::Responses)
            | (Protocol::OpenaiResponses, Operation::Responses) => {
                (ConnectionProtocol::OpenaiResponses, "/responses")
            }
            (Protocol::Anthropic, Operation::Chat) => {
                (ConnectionProtocol::Anthropic, "/v1/messages")
            }
            _ => continue,
        };
        let mut connection = base.clone();
        connection.path = Some(path.to_owned());
        connections.insert(protocol, connection);
    }
    connections
}

fn service_kind(operations: &[Operation]) -> Option<&'static str> {
    Some(match operations.first()? {
        Operation::Chat
        | Operation::Responses
        | Operation::Completion
        | Operation::Realtime
        | Operation::Live
        | Operation::CountTokens
        | Operation::Compaction => "llm",
        Operation::Embedding => "embedding",
        Operation::Speech => "tts",
        Operation::Transcription => "stt",
        Operation::ImageGeneration | Operation::ImageEdit | Operation::ImageVariation => "image",
        Operation::VideoGeneration | Operation::VideoEdit | Operation::VideoRemix => "video",
        Operation::Rerank => "rerank",
        Operation::Search => "search",
        Operation::Ocr => "ocr",
        Operation::Moderation => "moderation",
        Operation::Guardrail => "guardrail",
        Operation::Evaluation => "evaluation",
        Operation::Extraction => "extraction",
        Operation::Perception => "perception",
        _ => return None,
    })
}

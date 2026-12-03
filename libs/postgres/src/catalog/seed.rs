use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use compallm_core::{
    catalog::{
        AuthenticationKind, AuthenticationPatch, Catalog, ConnectionPatch, DefaultFields,
        DefaultSource, Document, Limit, LimitKind, Operation, PlacementKind, Price, Protocol,
        ProviderPatch, Rate, Reference, Rule, Section, SourceReference, parse_documents,
        parse_yaml_documents, set_fields,
    },
    provider::{
        ApiKeyAuthentication, ApiKeyConfiguration, ApiKeyHeader, Authentication, Connection,
        CustomAuthentication, EndpointMode, EndpointRequirements, OAuthAuthentication,
        Protocol as ConnectionProtocol,
    },
};
use sea_orm::{
    ConnectionTrait, DbErr, ExprTrait,
    prelude::BigDecimal,
    sea_query::{Expr, Query},
};
use serde_json::{Value, json};

pub(crate) async fn insert(
    db: &impl ConnectionTrait,
    source_code: &str,
    bundles: &[(&str, &str)],
) -> Result<(), DbErr> {
    let rows = load(bundles, source_code).map_err(|error| DbErr::Custom(format!("{error:#}")))?;
    rows.sources.insert(db, "catalog_sources").await?;
    rows.books.insert(db, "price_books").await?;
    rows.providers.insert(db, "catalog_providers").await?;
    rows.models.insert(db, "catalog_models").await?;
    rows.capabilities.insert(db, "model_capabilities").await?;
    rows.rates.insert(db, "price_rates").await?;
    rows.rules.insert(db, "rules").await?;
    rows.defaults.insert(db, "default_sources").await?;
    Ok(())
}

fn load(bundles: &[(&str, &str)], source_code: &str) -> Result<Rows> {
    let mut documents = Vec::new();
    let mut providers = BTreeMap::new();
    let mut models = BTreeMap::new();
    for (filename, yaml) in bundles {
        let bundle = parse_documents(yaml).with_context(|| format!("reading {filename}"))?;
        if bundle.iter().any(|document| match document {
            Document::Provider(resource) => resource.base.is_some(),
            Document::Model(resource) => resource.base.is_some(),
            Document::Proxy(_) => false,
        }) {
            for (document, mut definition) in
                bundle.iter().zip(parse_yaml_documents::<Value>(yaml)?)
            {
                let (metadata, base, definitions) = match document {
                    Document::Provider(resource) => {
                        (&resource.metadata, &resource.base, &mut providers)
                    }
                    Document::Model(resource) => (&resource.metadata, &resource.base, &mut models),
                    Document::Proxy(_) => continue,
                };
                if let Some(base) = base {
                    definition
                        .as_object_mut()
                        .context("expected a catalog document")?
                        .retain(|key, _| matches!(key.as_str(), "set" | "rules" | "fallback"));
                    definitions.insert(metadata.reference(), (base.clone(), definition));
                }
            }
        }
        documents.extend(bundle);
    }
    let catalog = Catalog::try_from(documents)?;
    ensure!(
        catalog.proxies().is_empty(),
        "the public catalog cannot install a proxy"
    );
    Rows::from_catalog(catalog, source_code, providers, models)
}

struct Table {
    columns: &'static [&'static str],
    rows: Vec<Expr>,
}

impl Table {
    const fn new(columns: &'static [&'static str]) -> Self {
        Self {
            columns,
            rows: Vec::new(),
        }
    }

    fn push<const N: usize>(&mut self, row: [Expr; N]) {
        debug_assert_eq!(N, self.columns.len());
        self.rows.extend(row);
    }

    async fn insert(self, db: &impl ConnectionTrait, table: &'static str) -> Result<(), DbErr> {
        const ROWS_PER_INSERT: usize = 512;
        let mut rows = self.rows.into_iter();
        while rows.len() != 0 {
            let mut query = Query::insert();
            query
                .into_table(table)
                .columns(self.columns.iter().copied());
            let batch = usize::min(ROWS_PER_INSERT, rows.len() / self.columns.len());
            for _ in 0..batch {
                query
                    .values((&mut rows).take(self.columns.len()))
                    .map_err(|error| DbErr::Custom(error.to_string()))?;
            }
            db.execute(&query).await?;
        }
        Ok(())
    }
}

struct Rows {
    sources: Table,
    providers: Table,
    models: Table,
    capabilities: Table,
    books: Table,
    rates: Table,
    rules: Table,
    defaults: Table,
    next: u64,
    source_urls: BTreeMap<String, u64>,
}

impl Default for Rows {
    fn default() -> Self {
        Self {
            sources: Table::new(&["id", "name", "details"]),
            providers: Table::new(&[
                "id",
                "resource_id",
                "namespace",
                "resource_key",
                "revision",
                "set_fields",
                "use_id",
                "definition",
                "name",
                "connection",
                "config_url",
                "headers",
                "authentication_options",
                "source_id",
            ]),
            models: Table::new(&[
                "id",
                "provider_id",
                "resource_id",
                "namespace",
                "resource_key",
                "revision",
                "set_fields",
                "use_id",
                "definition",
                "upstream_model_id",
                "service_kind",
                "listed",
                "operations",
                "schedules",
                "reported_cost_adapter",
                "conversion_credit_unit",
                "conversion_amount",
                "conversion_currency",
                "conversion_source_id",
                "connections",
                "headers",
                "body_defaults",
                "request_parameters",
                "context_window",
                "max_input_tokens",
                "max_output_tokens",
                "min_output_tokens",
                "price_book_id",
                "source_id",
            ]),
            capabilities: Table::new(&["model_id", "capability", "configuration"]),
            books: Table::new(&[
                "id",
                "name",
                "billing_kind",
                "explicit_unknown",
                "source_id",
            ]),
            rates: Table::new(&[
                "id",
                "price_book_id",
                "meter",
                "kind",
                "amount",
                "per_quantity",
                "unit",
                "currency",
                "credit_unit",
                "covered_by_meter",
                "estimate",
                "source_id",
                "note",
            ]),
            rules: Table::new(&[
                "id",
                "catalog_provider_id",
                "catalog_model_id",
                "name",
                "priority",
                "when_cel",
                "then_changes",
                "then_price_book_id",
            ]),
            defaults: Table::new(&[
                "id",
                "catalog_provider_id",
                "catalog_model_id",
                "section",
                "position",
                "kind",
                "source_catalog_provider_id",
                "source_catalog_model_id",
                "fields",
                "source_fields",
                "adapter",
                "max_age_seconds",
                "estimate",
            ]),
            // Migration IDs occupy a fixed range apart from IDs assigned by the application sequence.
            next: 1_000_000_000,
            source_urls: BTreeMap::new(),
        }
    }
}

impl Rows {
    fn from_catalog(
        catalog: Catalog,
        source_code: &str,
        mut provider_definitions: BTreeMap<Reference, (Reference, Value)>,
        mut model_definitions: BTreeMap<Reference, (Reference, Value)>,
    ) -> Result<Self> {
        let mut rows = Self::default();
        let source = rows.next_id();
        rows.source_urls.insert(source_code.to_owned(), source);
        rows.sources.push([
            id(source),
            Expr::val(source_code),
            Expr::val(json!({"references": [{"code": source_code, "id": ""}]})),
        ]);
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
            let (use_id, definition) = provider_definitions
                .remove(reference)
                .map_or((None, None), |(base, definition)| {
                    (Some(provider_ids[&base]), Some(definition))
                });
            let name = provider.metadata.name();
            let auth = authentication(provider.set.authentication.as_ref())?;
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
            rows.providers.push([
                id(provider_id),
                id(provider.metadata.id()),
                Expr::val(provider.metadata.namespace()),
                Expr::val(provider.metadata.name()),
                id(provider.metadata.revision()),
                Expr::val(set_fields(&provider.set)?),
                optional_id(use_id),
                Expr::val(definition),
                Expr::val(name),
                Expr::val(stored_connection),
                Expr::val(
                    provider
                        .set
                        .config_url
                        .as_ref()
                        .and_then(compallm_core::catalog::ConfigUrl::url),
                ),
                Expr::val(json!(
                    provider.set.headers.as_ref().cloned().unwrap_or_default()
                )),
                Expr::val(json!(auth.into_iter().collect::<Vec<_>>())),
                id(source),
            ]);
            for (name, rule) in &provider.rules {
                if let Rule::Active(rule) = rule {
                    authentication(rule.set.authentication.as_ref())?;
                    rows.rule(
                        Owner::Provider(provider_id),
                        name,
                        rule.priority,
                        &rule.when,
                        serde_json::to_value(&rule.set)?,
                        None,
                    );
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
            let (use_id, definition) = model_definitions
                .remove(reference)
                .map_or((None, None), |(base, definition)| {
                    (Some(model_ids[&base]), Some(definition))
                });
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
                .map(|price| rows.price_book(&reference.to_string(), price, source));
            let conversion_source = patch
                .credit_conversion
                .as_ref()
                .map(|conversion| rows.ensure_source(&conversion.source));
            let limits = patch.limits.clone().unwrap_or_default();
            let operations = patch.operations.as_deref().unwrap_or_default();
            let mut fields = set_fields(patch)?;
            explicit_limit_states(&limits, &mut fields);
            rows.models.push([
                id(model_id),
                id(provider_id),
                id(model.metadata.id()),
                Expr::val(model.metadata.namespace()),
                Expr::val(model.metadata.name()),
                id(model.metadata.revision()),
                Expr::val(fields),
                optional_id(use_id),
                Expr::val(definition),
                Expr::val(patch.model.as_deref()),
                enum_value(service_kind(operations), "service_kind"),
                Expr::val(listed.contains(reference)),
                Expr::val(
                    operations
                        .iter()
                        .map(|operation| operation.as_str().to_owned())
                        .collect::<Vec<_>>(),
                )
                .as_enum("operation[]"),
                Expr::val(
                    patch
                        .schedule
                        .as_ref()
                        .map(serde_json::to_value)
                        .transpose()?,
                ),
                Expr::val(
                    patch
                        .reported_cost
                        .as_ref()
                        .map(|value| value.adapter.as_str()),
                ),
                enum_value(
                    patch
                        .credit_conversion
                        .as_ref()
                        .map(|value| value.unit.as_str()),
                    "pricing_credit_unit",
                ),
                Expr::val(
                    patch
                        .credit_conversion
                        .as_ref()
                        .map(|value| value.amount_per_credit.value()),
                ),
                enum_value(
                    patch
                        .credit_conversion
                        .as_ref()
                        .map(|value| value.currency.as_str()),
                    "currency_code",
                ),
                optional_id(conversion_source),
                Expr::val(serde_json::to_value(connections(provider, operations)?)?),
                Expr::val(json!(
                    patch
                        .request
                        .as_ref()
                        .and_then(|value| value.headers.as_ref())
                        .cloned()
                        .unwrap_or_default()
                )),
                Expr::val(json!(
                    patch
                        .request
                        .as_ref()
                        .and_then(|value| value.body.as_ref())
                        .cloned()
                        .unwrap_or_default()
                )),
                Expr::val(
                    patch
                        .request
                        .as_ref()
                        .and_then(|request| request.parameters.as_ref())
                        .map(serde_json::to_value)
                        .transpose()?
                        .unwrap_or_else(|| json!({})),
                ),
                limit(limits.context),
                limit(limits.input),
                limit(limits.output),
                limit(limits.output_min),
                optional_id(book),
                id(source),
            ]);
            if let Some(capabilities) = &patch.capabilities {
                for (capability, configuration) in capabilities {
                    rows.capabilities.push([
                        id(model_id),
                        enum_value(Some(capability.as_str()), "capability"),
                        Expr::val(json!(configuration)),
                    ]);
                }
            }
            for (name, rule) in &model.rules {
                if let Rule::Active(rule) = rule {
                    let mut action = serde_json::to_value(&rule.set)?;
                    if let Some(action) = action.as_object_mut() {
                        action.remove("price");
                    }
                    let book = rule.set.price.as_ref().map(|price| {
                        rows.price_book(&format!("{reference}/{name}"), price, source)
                    });
                    rows.rule(
                        Owner::Model(model_id),
                        name,
                        rule.priority,
                        &rule.when,
                        action,
                        book,
                    );
                }
            }
            rows.default_sources(Owner::Model(model_id), &model.fallback, &model_ids)?;
        }
        Ok(rows)
    }
}

fn id(id: u64) -> Expr {
    Expr::val(BigDecimal::from(id))
}

fn optional_id(id: Option<u64>) -> Expr {
    Expr::val(id.map(BigDecimal::from))
}

fn enum_value(value: Option<&str>, kind: &'static str) -> Expr {
    Expr::val(value).as_enum(kind)
}

fn limit(value: Option<Limit>) -> Expr {
    Expr::val(value.and_then(Limit::numeric).map(i64::from))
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

impl Rows {
    fn next_id(&mut self) -> u64 {
        let next = self.next;
        self.next += 1;
        next
    }

    fn ensure_source(&mut self, url: &str) -> u64 {
        if let Some(&source) = self.source_urls.get(url) {
            return source;
        }
        let source = self.next_id();
        self.source_urls.insert(url.to_owned(), source);
        self.sources.push([
            id(source),
            Expr::val(url),
            Expr::val(json!({"references": [{"kind": "documentation", "url": url, "status": "imported"}]})),
        ]);
        source
    }

    fn price_book(&mut self, name: &str, price: &Price, source: u64) -> u64 {
        let book = self.next_id();
        let kind = match price {
            Price::Rates(rates) if rates.values().any(|rate| matches!(rate, Rate::Metered(_))) => {
                "metered"
            }
            _ => "unknown",
        };
        self.books.push([
            id(book),
            Expr::val(name),
            enum_value(Some(kind), "billing_kind"),
            Expr::val(matches!(price, Price::Unknown(_))),
            id(source),
        ]);
        if let Price::Rates(rates) = price {
            for (&meter, rate) in rates {
                let row_id = self.next_id();
                let (
                    kind,
                    amount,
                    quantity,
                    unit,
                    currency,
                    credit,
                    covered,
                    estimate,
                    evidence,
                    note,
                ) = match rate {
                    Rate::Unknown(_) => (
                        "unknown", None, None, None, None, None, None, false, source, None,
                    ),
                    Rate::Covered(rate) => (
                        "covered_by_meter",
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some(rate.covered_by.as_str()),
                        false,
                        source,
                        None,
                    ),
                    Rate::Metered(rate) => (
                        "metered",
                        Some(rate.amount.value()),
                        Some(rate.per.quantity.value()),
                        meter
                            .fixed_unit()
                            .is_none()
                            .then_some(rate.per.unit.as_str()),
                        rate.currency.as_ref().map(|currency| currency.as_str()),
                        rate.credit_unit.map(|credit| credit.as_str()),
                        None,
                        rate.estimate,
                        rate.source
                            .as_deref()
                            .map_or(source, |url| self.ensure_source(url)),
                        rate.note.as_deref(),
                    ),
                };
                self.rates.push([
                    id(row_id),
                    id(book),
                    enum_value(Some(meter.as_str()), "usage_meter"),
                    enum_value(Some(kind), "price_rate_kind"),
                    Expr::val(amount),
                    Expr::val(quantity),
                    enum_value(unit, "billing_unit"),
                    enum_value(currency, "currency_code"),
                    enum_value(credit, "pricing_credit_unit"),
                    enum_value(covered, "usage_meter"),
                    Expr::val(estimate),
                    id(evidence),
                    Expr::val(note),
                ]);
            }
        }
        book
    }

    fn rule(
        &mut self,
        owner: Owner,
        name: &str,
        priority: i32,
        when: &str,
        changes: Value,
        book: Option<u64>,
    ) {
        let rule = self.next_id();
        let [provider, model] = owner.ids();
        self.rules.push([
            id(rule),
            optional_id(provider),
            optional_id(model),
            Expr::val(name),
            Expr::val(priority),
            Expr::val(when),
            Expr::val(changes),
            optional_id(book),
        ]);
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
                    SourceReference::Provider(_) => ("provider_metadata", None, None),
                    SourceReference::Definition(reference) => {
                        let referenced = references
                            .get(reference)
                            .copied()
                            .context("unknown definition source")?;
                        match owner {
                            Owner::Provider(_) => ("definition", Some(referenced), None),
                            Owner::Model(_) => ("definition", None, Some(referenced)),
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
                self.defaults.push([
                    id(default_id),
                    optional_id(provider),
                    optional_id(model),
                    enum_value(Some(section.as_str()), "fallback_section"),
                    Expr::val(i32::try_from(position)?),
                    enum_value(Some(kind), "fallback_source_kind"),
                    optional_id(provider_source),
                    optional_id(model_source),
                    Expr::val(fields),
                    Expr::val(source_fields),
                    Expr::val(source.adapter.as_deref()),
                    Expr::val(source.max_age_seconds.map(i32::try_from).transpose()?),
                    Expr::val(source.estimate),
                ]);
            }
        }
        Ok(())
    }
}

fn authentication(patch: Option<&AuthenticationPatch>) -> Result<Option<Authentication>> {
    let Some(patch) = patch else {
        return Ok(None);
    };
    ensure!(
        patch.credential_ref.is_none(),
        "public catalog must not bind a credential"
    );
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
    Ok(match patch.kind {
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
        Some(AuthenticationKind::Adapter) => {
            ensure!(
                patch.name.as_deref().is_some_and(|name| !name.is_empty()),
                "custom authentication requires a named adapter"
            );
            Some(Authentication::Custom(CustomAuthentication {
                adapter: patch.name.clone(),
                parameters: BTreeMap::new(),
                required_inputs: Vec::new(),
            }))
        }
    })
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
) -> Result<BTreeMap<ConnectionProtocol, Connection>> {
    let mut connections = BTreeMap::new();
    let config = provider.connection.as_ref();
    let Some(protocol) = config.and_then(|connection| connection.protocol) else {
        return Ok(connections);
    };
    let base = connection(config, authentication(provider.authentication.as_ref())?);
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
    Ok(connections)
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

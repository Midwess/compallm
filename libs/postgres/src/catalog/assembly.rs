use super::entities::{Capability, UsageMeter, capability, model, provider, rate, rule};
use crate::postgres_connection::PostgresConnection;
use compallm_core::catalog::{CatalogRule, ModelCatalog, ProviderCatalog, configuration::*};
use sea_orm::{
    ActiveEnum, ColumnTrait, DbErr, EntityTrait, QueryFilter, QueryOrder,
    prelude::{BigDecimal, Decimal},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub(crate) const CUSTOM_FIELDS: [(&str, &str); 6] = [
    ("contextLimitEnabled", "limits.context"),
    ("inputLimitEnabled", "limits.input"),
    ("outputLimitEnabled", "limits.output"),
    ("inputPriceEnabled", "price.uncached_input_tokens"),
    ("outputPriceEnabled", "price.output_tokens"),
    ("cachedPriceEnabled", "price.cache_read_tokens"),
];

#[derive(Clone, Debug)]
pub struct ModelRecord {
    pub row_id: u64,
    pub catalog: ModelCatalog,
}

impl ModelRecord {
    pub(crate) fn into_catalog(self) -> ModelCatalog {
        self.catalog
    }
}

impl From<ModelRecord> for ModelCatalog {
    fn from(value: ModelRecord) -> Self {
        value.catalog
    }
}

pub(crate) fn decode<T: DeserializeOwned>(value: Value) -> Result<T, DbErr> {
    serde_json::from_value(value)
        .map_err(|error| DbErr::Custom(format!("invalid stored catalog configuration: {error}")))
}

pub(crate) fn encode<T: Serialize>(value: T) -> Result<Value, DbErr> {
    serde_json::to_value(value)
        .map_err(|error| DbErr::Custom(format!("invalid catalog configuration: {error}")))
}

pub(crate) fn decode_connection(mut value: Value) -> Result<Connection, DbErr> {
    if let Some(object) = value.as_object_mut() {
        for key in ["protocol", "parameters", "adapter", "compatibility"] {
            object.remove(key);
        }
    }
    decode(value)
}

impl TryFrom<provider::Model> for ProviderCatalog {
    type Error = DbErr;

    fn try_from(value: provider::Model) -> Result<Self, Self::Error> {
        let mut connection = value.connection;
        let fields = connection
            .as_object_mut()
            .ok_or_else(|| DbErr::Custom("invalid catalog provider connection".into()))?;
        let connection_protocol = fields.remove("protocol").map(decode).transpose()?;
        let connection_parameters = fields
            .remove("parameters")
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            revision_id: value
                .id
                .0
                .to_plain_string()
                .parse()
                .map_err(|error: std::num::ParseIntError| DbErr::Custom(error.to_string()))?,
            id: value.resource_key,
            research_id: value
                .source_id
                .map_or_else(String::new, |id| id.to_plain_string()),
            name: value.name,
            description: value.description,
            logo_url: value.logo_url,
            connection: decode_connection(connection)?,
            connection_protocol,
            connection_parameters,
            config_url: value.config_url,
            authentication_options: decode(value.authentication_options)?,
            headers: decode(value.headers)?,
            rules: Vec::new(),
        })
    }
}

impl<T: DeserializeOwned> TryFrom<rule::Model> for CatalogRule<T> {
    type Error = DbErr;

    fn try_from(row: rule::Model) -> Result<Self, DbErr> {
        Ok(Self {
            name: row.name,
            condition: row.when_cel,
            priority: row.priority,
            changes: decode(row.then_changes)?,
            price_book_id: row
                .then_price_book_id
                .map(|id| id.to_plain_string().parse())
                .transpose()
                .map_err(|_| DbErr::Custom("invalid catalog rule price book ID".into()))?,
            remove_price_rates: row
                .remove_price_rates
                .into_iter()
                .map(|meter| decode(Value::String(meter.to_value())))
                .collect::<Result<_, _>>()?,
        })
    }
}

struct PriceRows(Vec<rate::Model>);

impl PriceRows {
    fn rate(&self, meter: UsageMeter) -> Option<Rate> {
        let row = self.0.iter().find(|row| row.meter == meter)?;
        Some(Rate {
            amount: Some(
                Decimal::from_str_exact(&row.amount.as_ref()?.normalized().to_plain_string())
                    .ok()?,
            ),
            currency: Some(row.currency.filter(|code| code.is_fiat())?.to_value()),
            quantity: Some(
                row.per_quantity
                    .as_ref()?
                    .normalized()
                    .to_plain_string()
                    .parse()
                    .ok()?,
            ),
        })
    }

    fn input(&self) -> Option<CapabilityPricing> {
        let cache = self
            .rate(UsageMeter::CacheReadTokens)
            .map(|rate| CachePricing::SeparateRate(CacheTokenRate { rate }));
        let rate = self
            .rate(UsageMeter::UncachedInputTokens)
            .or_else(|| self.rate(UsageMeter::InputTokens));
        if rate.is_none() && cache.is_none() {
            return None;
        }
        Some(token_rate(rate.unwrap_or_default(), cache))
    }

    fn output(&self) -> Option<CapabilityPricing> {
        self.rate(UsageMeter::OutputTokens)
            .map(|rate| token_rate(rate, None))
    }
}

fn token_rate(rate: Rate, cache: Option<CachePricing>) -> CapabilityPricing {
    CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(CapabilityRates::Token(
        CapabilityTokenRate { rate, cache },
    )))
}

fn supported<T>(config: T) -> CapabilitySupport<T> {
    CapabilitySupport::supported(config, None)
}

fn flag(yes: Option<bool>) -> FeatureSupport {
    match yes {
        Some(true) => supported(BasicCapability {}),
        Some(false) => CapabilitySupport::Unsupported,
        None => CapabilitySupport::Unknown,
    }
}

fn limit<T: TryInto<u32>>(value: Option<T>) -> Option<u32> {
    value.and_then(|value| value.try_into().ok())
}

fn format_list(value: &Value) -> Option<Vec<String>> {
    serde_json::from_value(value["formats"].clone()).ok()
}

fn configured_limit(configuration: &Value, field: &str) -> Option<u32> {
    limit(configuration[field].as_u64())
}

fn thinking(capability: &capability::Model) -> Thinking {
    let config = &capability.configuration;
    let mut effort_mapping: EffortMapping =
        serde_json::from_value(config["effortMapping"].clone()).unwrap_or_default();
    if let Some(efforts) = config["efforts"].as_array() {
        for effort in efforts {
            if let (Ok(level), Some(name)) = (
                serde_json::from_value::<EffortLevel>(effort.clone()),
                effort.as_str(),
            ) {
                effort_mapping
                    .entry(level)
                    .or_insert_with(|| name.to_owned());
            }
        }
    }
    let default_effort = serde_json::from_value(config["defaultEffort"].clone())
        .ok()
        .filter(|level| effort_mapping.contains_key(level));
    let budget = limit(capability.max_thinking_tokens).map(|max_tokens| ThinkingBudget {
        min_tokens: limit(capability.min_thinking_tokens),
        max_tokens,
    });
    Thinking {
        effort_mapping,
        default_effort,
        budget,
    }
}

struct Projection {
    row: model::Model,
    provider_key: String,
    capabilities: Vec<capability::Model>,
    prices: PriceRows,
}

impl TryFrom<Projection> for ModelRecord {
    type Error = DbErr;

    fn try_from(
        Projection {
            row,
            provider_key,
            capabilities,
            prices,
        }: Projection,
    ) -> Result<Self, Self::Error> {
        let row_id = row
            .id
            .0
            .normalized()
            .to_plain_string()
            .parse()
            .map_err(|_| DbErr::Custom("invalid catalog revision ID".into()))?;
        let limits = capabilities
            .iter()
            .find(|capability| {
                capability.context_window.is_some()
                    || capability.max_input_tokens.is_some()
                    || capability.max_output_tokens.is_some()
                    || capability.min_output_tokens.is_some()
            })
            .map(|capability| ModelLimits {
                context_tokens: limit(capability.context_window),
                max_input_tokens: (capability.capability != Capability::Text
                    || capability.configuration["input"].as_bool() == Some(false))
                .then(|| limit(capability.max_input_tokens))
                .flatten(),
                max_output_tokens: (capability.capability != Capability::Text
                    || capability.configuration["output"].as_bool() == Some(false))
                .then(|| limit(capability.max_output_tokens))
                .flatten(),
                min_output_tokens: limit(capability.min_output_tokens),
            })
            .unwrap_or_default();
        let mut catalog = ModelCatalog {
            id: row.resource_key,
            revision_id: Some(row_id),
            custom_fields: if row.user_id.is_some() {
                CUSTOM_FIELDS
                    .iter()
                    .filter(|(_, path)| {
                        row.set_fields
                            .iter()
                            .any(|value| value.strip_prefix("override.") == Some(*path))
                    })
                    .map(|(name, _)| (*name).into())
                    .collect()
            } else {
                Default::default()
            },
            research_id: row.organization_id.is_none().then(|| {
                row.source_id
                    .map_or_else(String::new, |id| id.to_plain_string())
            }),
            provider_catalog_id: provider_key,
            name: row.upstream_model_id,
            display_name: row.display_name,
            description: row.description,
            service_kind: row
                .service_kind
                .and_then(|kind| serde_json::from_value(Value::String(kind.to_value())).ok()),
            connections: if row.connections.is_object() {
                let mut connections = BTreeMap::new();
                if let Value::Object(values) = row.connections {
                    for (name, value) in values {
                        if let Ok(protocol) = serde_json::from_value(Value::String(name)) {
                            connections.insert(protocol, decode_connection(value)?);
                        }
                    }
                }
                connections
            } else {
                return Err(DbErr::Custom("invalid stored model connections".into()));
            },
            headers: decode(row.headers)?,
            body_defaults: decode(row.body_defaults)?,
            text: Default::default(),
            vision: Default::default(),
            pdf: Default::default(),
            audio: Default::default(),
            video: Default::default(),
            image_generation: Default::default(),
            tools: Default::default(),
            structured_output: Default::default(),
            search: Default::default(),
            limits,
            billing: None,
            route_selection: None,
            price_book_id: row
                .price_book_id
                .map(|id| id.to_plain_string().parse())
                .transpose()
                .map_err(|_| DbErr::Custom("invalid catalog price book ID".into()))?,
            operation_kinds: row
                .operations
                .unwrap_or_default()
                .into_iter()
                .map(|value| decode(Value::String(value.to_value())))
                .collect::<Result<_, _>>()?,
            request_parameters: decode(row.request_parameters)?,
            schedules: row.schedules.map(decode).transpose()?.unwrap_or_default(),
            rules: Vec::new(),
        };
        let reasoning = capabilities
            .iter()
            .find(|row| row.capability == Capability::Reasoning)
            .map(|row| supported(thinking(row)))
            .unwrap_or_default();
        for cap in capabilities {
            let config = &cap.configuration;
            match cap.capability {
                Capability::Text => {
                    if config["input"].as_bool() != Some(false) {
                        catalog.text.input = CapabilitySupport::supported(
                            TextInput {
                                max_tokens: limit(cap.max_input_tokens),
                            },
                            prices.input(),
                        );
                    }
                    if config["output"].as_bool() != Some(false) {
                        catalog.text.output = CapabilitySupport::supported(
                            TextGeneration {
                                max_tokens: limit(cap.max_output_tokens),
                                thinking: reasoning.clone(),
                            },
                            prices.output(),
                        );
                    }
                }
                Capability::Vision => {
                    catalog.vision = supported(VisionCapability {
                        formats: format_list(config),
                        max_images: configured_limit(config, "maxImages"),
                    })
                }
                Capability::Pdf => {
                    catalog.pdf = supported(PdfCapability {
                        max_files: configured_limit(config, "maxFiles"),
                        max_pages: configured_limit(config, "maxPages"),
                    })
                }
                Capability::Audio | Capability::AudioGeneration => {
                    let projected = supported(AudioCapability {
                        formats: format_list(config),
                        max_duration_ms: configured_limit(config, "maxDurationMs"),
                        max_bytes: configured_limit(config, "maxBytesPerItem"),
                    });
                    if cap.capability == Capability::Audio {
                        catalog.audio.input = projected;
                    } else {
                        catalog.audio.output = projected;
                    }
                }
                Capability::Video => {
                    catalog.video = supported(VideoCapability {
                        formats: format_list(config),
                        max_duration_ms: configured_limit(config, "maxDurationMs"),
                        ..Default::default()
                    })
                }
                Capability::ImageGeneration => {
                    catalog.image_generation = supported(ImageGenerationCapability {
                        formats: format_list(config),
                        max_images: configured_limit(config, "maxImages"),
                    })
                }
                Capability::ToolCall => {
                    catalog.tools.calling = supported(ToolCallingCapability {
                        max_tools: configured_limit(config, "maxTools"),
                    });
                    catalog.tools.parallel_calls = flag(config["parallelCalls"].as_bool());
                }
                Capability::ForcedToolChoice => catalog.tools.forced_choice = flag(Some(true)),
                Capability::StructuredOutput => {
                    catalog.structured_output = supported(StructuredOutputCapability {
                        json_mode: flag(config["jsonMode"].as_bool()),
                        json_schema: flag(config["jsonSchema"].as_bool()),
                    })
                }
                Capability::Search => {
                    catalog.search = supported(SearchCapability {
                        max_results: configured_limit(config, "maxResults"),
                    })
                }
                _ => {}
            }
        }
        Ok(Self { row_id, catalog })
    }
}

pub(crate) async fn provider_rules(
    db: &PostgresConnection,
    ids: impl Iterator<Item = BigDecimal>,
) -> Result<HashMap<BigDecimal, Vec<rule::Model>>, DbErr> {
    let mut grouped = HashMap::<_, Vec<_>>::new();
    for row in rule::Entity::find()
        .filter(rule::Column::CatalogProviderId.is_in(ids))
        .order_by_desc(rule::Column::Priority)
        .order_by_asc(rule::Column::Name)
        .all(db)
        .await?
    {
        if let Some(id) = row.catalog_provider_id.as_ref() {
            grouped.entry(id.clone()).or_default().push(row);
        }
    }
    Ok(grouped)
}

pub(crate) async fn resolve(
    db: &PostgresConnection,
    rows: Vec<model::Model>,
) -> Result<Vec<ModelRecord>, DbErr> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let provider_keys: HashMap<_, _> = provider::Entity::find()
        .filter(provider::Column::Id.is_in(rows.iter().map(|row| row.provider_id.clone())))
        .all(db)
        .await?
        .into_iter()
        .map(|record| (record.id.0, record.resource_key))
        .collect();
    let mut capabilities: HashMap<BigDecimal, Vec<_>> = HashMap::new();
    for item in capability::Entity::find()
        .filter(capability::Column::ModelId.is_in(rows.iter().map(|row| row.id.clone())))
        .all(db)
        .await?
    {
        capabilities
            .entry(item.model_id.0.clone())
            .or_default()
            .push(item);
    }
    let book_ids: std::collections::HashSet<_> = rows
        .iter()
        .filter_map(|row| row.price_book_id.clone())
        .collect();
    let mut rates: HashMap<BigDecimal, Vec<_>> = HashMap::new();
    if !book_ids.is_empty() {
        for item in rate::Entity::find()
            .filter(rate::Column::PriceBookId.is_in(book_ids))
            .all(db)
            .await?
        {
            rates
                .entry(item.price_book_id.clone())
                .or_default()
                .push(item);
        }
    }
    let mut rules = HashMap::<_, Vec<_>>::new();
    for row in rule::Entity::find()
        .filter(rule::Column::CatalogModelId.is_in(rows.iter().map(|row| row.id.0.clone())))
        .order_by_desc(rule::Column::Priority)
        .order_by_asc(rule::Column::Name)
        .all(db)
        .await?
    {
        if let Some(id) = row.catalog_model_id.as_ref() {
            rules.entry(id.clone()).or_default().push(row);
        }
    }
    rows.into_iter()
        .map(|row| {
            let provider_key = provider_keys
                .get(&row.provider_id)
                .cloned()
                .ok_or_else(|| DbErr::Custom("catalog provider revision unavailable".into()))?;
            let prices = PriceRows(
                row.price_book_id
                    .as_ref()
                    .and_then(|book| rates.get(book))
                    .cloned()
                    .unwrap_or_default(),
            );
            let capabilities = capabilities.remove(&row.id.0).unwrap_or_default();
            let rules = rules.remove(&row.id.0).unwrap_or_default();
            let mut record = ModelRecord::try_from(Projection {
                row,
                provider_key,
                capabilities,
                prices,
            })?;
            record.catalog.rules = rules
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?;
            Ok(record)
        })
        .collect()
}

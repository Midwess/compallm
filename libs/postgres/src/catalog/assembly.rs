use super::entities::{self, Capability, UsageMeter, capability, model, provider, rate};
use crate::postgres_connection::PostgresConnection;
use compallm_core::{model::ModelCatalog, provider::*};
use sea_orm::{
    ActiveEnum, ColumnTrait, DbErr, EntityTrait, QueryFilter,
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
            connection: decode_connection(value.connection)?,
            config_url: value.config_url,
            authentication_options: decode(value.authentication_options)?,
            headers: decode(value.headers)?,
            models: Vec::new(),
        })
    }
}

struct PriceRows(Vec<rate::Model>);

impl PriceRows {
    fn rate(&self, meter: UsageMeter) -> Option<Rate> {
        let row = self.0.iter().find(|row| row.meter == meter)?;
        if row.kind != entities::PriceRateKind::Metered {
            return None;
        }
        Some(Rate {
            amount: Some(
                Decimal::from_str_exact(&row.amount.as_ref()?.normalized().to_plain_string())
                    .ok()?,
            ),
            currency: Some(row.currency?.to_value()),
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

fn thinking(config: &Value) -> Thinking {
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
    let budget =
        configured_limit(config, "maxThinkingTokenBudget").map(|max_tokens| ThinkingBudget {
            min_tokens: configured_limit(config, "minBudgetTokens"),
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
            limits: ModelLimits {
                context_tokens: limit(row.context_window),
            },
            billing: None,
            route_selection: None,
        };
        let reasoning = capabilities
            .iter()
            .find(|row| row.capability == Capability::Reasoning)
            .map(|row| supported(thinking(&row.configuration)))
            .unwrap_or_default();
        for cap in capabilities {
            let config = &cap.configuration;
            match cap.capability {
                Capability::Text => {
                    if config["input"].as_bool() != Some(false) {
                        catalog.text.input = CapabilitySupport::supported(
                            TextInput {
                                max_tokens: limit(row.max_input_tokens),
                            },
                            prices.input(),
                        );
                    }
                    if config["output"].as_bool() != Some(false) {
                        catalog.text.output = CapabilitySupport::supported(
                            TextGeneration {
                                max_tokens: limit(row.max_output_tokens),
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
            ModelRecord::try_from(Projection {
                row,
                provider_key,
                capabilities,
                prices,
            })
        })
        .collect()
}

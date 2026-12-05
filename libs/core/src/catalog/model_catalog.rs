use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use validify::ValidationErrors;

use super::{
    capability::CapabilityFields,
    configuration::{
        AudioCapabilities, BodyDefaults, CachePricing, CacheTokenRate, Capability,
        CapabilityPricing, CapabilityRates, CapabilitySupport, CapabilityTokenRate,
        CapabilityUsagePricing, Connection, EffortMapping, EndpointMode, EndpointRequirements,
        Headers, ImageGenerationCapability, ModelLimits, PdfCapability, Protocol, Rate,
        RouteSelection, SearchCapability, ServiceKind, StructuredOutputCapability,
        TextCapabilities, ToolCapabilities, VideoCapability, VisionCapability,
    },
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ModelCatalog {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_id: Option<u64>,
    #[serde(default)]
    pub custom_fields: std::collections::BTreeSet<String>,
    pub research_id: Option<String>,
    pub provider_catalog_id: String,
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub service_kind: Option<ServiceKind>,
    pub connections: BTreeMap<Protocol, Connection>,
    pub headers: Headers,
    pub body_defaults: BodyDefaults,
    pub text: TextCapabilities,
    pub vision: CapabilitySupport<VisionCapability>,
    pub pdf: CapabilitySupport<PdfCapability>,
    pub audio: AudioCapabilities,
    pub video: CapabilitySupport<VideoCapability>,
    pub image_generation: CapabilitySupport<ImageGenerationCapability>,
    pub tools: ToolCapabilities,
    pub structured_output: CapabilitySupport<StructuredOutputCapability>,
    pub search: CapabilitySupport<SearchCapability>,
    pub limits: ModelLimits,
    pub billing: Option<super::configuration::ModelBilling>,
    pub route_selection: Option<RouteSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_book_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operation_kinds: Vec<super::Operation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub request_parameters: super::RequestParameters,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub schedules: BTreeMap<String, super::Schedule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<super::CatalogRule<super::ModelPatch>>,
}

impl ModelCatalog {
    pub fn custom(
        name: String,
        service_kind: ServiceKind,
        protocol: Protocol,
        connection: Connection,
    ) -> Self {
        Self {
            id: String::new(),
            revision_id: None,
            custom_fields: Default::default(),
            research_id: None,
            provider_catalog_id: String::new(),
            name,
            display_name: None,
            description: None,
            service_kind: Some(service_kind),
            connections: [(protocol, connection)].into(),
            headers: Headers::new(),
            body_defaults: BodyDefaults::new(),
            text: TextCapabilities::default(),
            vision: CapabilitySupport::Unknown,
            pdf: CapabilitySupport::Unknown,
            audio: AudioCapabilities::default(),
            video: CapabilitySupport::Unknown,
            image_generation: CapabilitySupport::Unknown,
            tools: ToolCapabilities::default(),
            structured_output: CapabilitySupport::Unknown,
            search: CapabilitySupport::Unknown,
            limits: ModelLimits::default(),
            billing: None,
            route_selection: None,
            price_book_id: None,
            operation_kinds: Vec::new(),
            request_parameters: BTreeMap::new(),
            schedules: BTreeMap::new(),
            rules: Vec::new(),
        }
    }

    pub fn selected_connection(&self) -> Option<(Protocol, &Connection)> {
        let mut connections = self.connections.iter();
        let (protocol, connection) = connections.next()?;
        if connections.next().is_some() {
            return None;
        }
        Some((*protocol, connection))
    }

    pub(crate) fn capability_fields(&self) -> CapabilityFields<'_> {
        CapabilityFields {
            text: &self.text,
            vision: &self.vision,
            pdf: &self.pdf,
            audio: &self.audio,
            video: &self.video,
            image_generation: &self.image_generation,
            tools: &self.tools,
            structured_output: &self.structured_output,
            search: &self.search,
        }
    }
    pub fn supported_capabilities(&self) -> Vec<Capability> {
        self.capability_fields().supported()
    }
    pub fn unknown_capabilities(&self) -> Vec<Capability> {
        self.capability_fields().unknown()
    }
    pub fn unsupported_capabilities(&self) -> Vec<Capability> {
        self.capability_fields().unsupported()
    }

    pub fn set_endpoint_path(
        &mut self,
        protocol: Option<Protocol>,
        path: String,
    ) -> Result<(), ValidationErrors> {
        let protocol = protocol.ok_or_else(|| invalid_catalog("Choose a text operation."))?;
        self.connections
            .entry(protocol)
            .or_insert_with(|| Connection {
                base_url: None,
                path: None,
                timeout_ms: None,
                query: Default::default(),
                authentication: None,
                endpoint: EndpointRequirements {
                    mode: EndpointMode::Unknown,
                    url_template: None,
                    required_inputs: Vec::new(),
                },
            })
            .path = Some(path);
        Ok(())
    }

    pub fn set_token_limits(
        &mut self,
        context: Option<u32>,
        input: Option<u32>,
        output: Option<u32>,
        default: Option<&Self>,
    ) {
        self.set_override("contextLimitEnabled", context.is_some());
        self.set_override("inputLimitEnabled", input.is_some());
        self.set_override("outputLimitEnabled", output.is_some());

        self.limits.context_tokens =
            context.or_else(|| default.and_then(|model| model.limits.context_tokens));
        if let CapabilitySupport::Supported { configuration, .. } = &mut self.text.input {
            configuration.max_tokens = input.or_else(|| default?.token_limits().max_input_tokens);
            self.limits.max_input_tokens = None;
        }
        if let CapabilitySupport::Supported { configuration, .. } = &mut self.text.output {
            configuration.max_tokens = output.or_else(|| default?.token_limits().max_output_tokens);
            self.limits.max_output_tokens = None;
        }
    }

    pub fn token_limits(&self) -> ModelLimits {
        let mut limits = self.limits.clone();
        if let Some(input) = self.text.input.configuration() {
            limits.max_input_tokens = input.max_tokens;
        }
        if let Some(output) = self.text.output.configuration() {
            limits.max_output_tokens = output.max_tokens;
        }
        limits
    }

    pub fn set_input_price(&mut self, amount: Option<Decimal>, default: Option<&Self>) {
        self.set_override("inputPriceEnabled", amount.is_some());
        if let CapabilitySupport::Supported { pricing, .. } = &mut self.text.input {
            *pricing = match amount {
                Some(amount) => {
                    let cache = match pricing.as_ref() {
                        Some(CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(
                            CapabilityRates::Token(rate),
                        ))) => rate.cache.clone(),
                        _ => None,
                    };
                    Some(fixed_price(amount, cache))
                }
                None => default
                    .and_then(|model| model.text.input.pricing())
                    .cloned(),
            };
        }
    }

    pub fn set_output_price(&mut self, amount: Option<Decimal>, default: Option<&Self>) {
        self.set_override("outputPriceEnabled", amount.is_some());
        if let CapabilitySupport::Supported { pricing, .. } = &mut self.text.output {
            *pricing = match amount {
                Some(amount) => Some(fixed_price(amount, None)),
                None => default
                    .and_then(|model| model.text.output.pricing())
                    .cloned(),
            };
        }
    }

    pub fn set_cached_price(
        &mut self,
        amount: Option<Decimal>,
        default: Option<&Self>,
    ) -> Result<(), ValidationErrors> {
        if let CapabilitySupport::Supported {
            pricing:
                Some(CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(CapabilityRates::Token(
                    rate,
                )))),
            ..
        } = &mut self.text.input
        {
            rate.cache = match amount {
                Some(amount) => Some(CachePricing::SeparateRate(CacheTokenRate {
                    rate: token_rate(amount),
                })),
                None => match default.and_then(|model| model.text.input.pricing()) {
                    Some(CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(
                        CapabilityRates::Token(default_rate),
                    ))) => default_rate.cache.clone(),
                    _ => None,
                },
            };
        } else if amount.is_some() {
            return Err(invalid_catalog(
                "A custom cached-input price requires fixed input pricing.",
            ));
        }
        self.set_override("cachedPriceEnabled", amount.is_some());
        Ok(())
    }

    pub fn set_capabilities(
        &mut self,
        capabilities: &[Capability],
    ) -> Result<(), ValidationErrors> {
        if !capabilities.contains(&Capability::Text) {
            return Err(invalid_catalog("Text models require the text capability."));
        }
        set_support(&mut self.vision, capabilities.contains(&Capability::Vision));
        set_support(&mut self.pdf, capabilities.contains(&Capability::Pdf));
        set_support(
            &mut self.audio.input,
            capabilities.contains(&Capability::Audio),
        );
        set_support(
            &mut self.audio.output,
            capabilities.contains(&Capability::AudioGeneration),
        );
        set_support(&mut self.video, capabilities.contains(&Capability::Video));
        set_support(
            &mut self.image_generation,
            capabilities.contains(&Capability::ImageGeneration),
        );
        set_support(&mut self.search, capabilities.contains(&Capability::Search));
        set_support(
            &mut self.tools.calling,
            capabilities.contains(&Capability::ToolCall),
        );
        set_support(
            &mut self.tools.forced_choice,
            capabilities.contains(&Capability::ForcedToolChoice),
        );
        set_support(
            &mut self.structured_output,
            capabilities.contains(&Capability::StructuredOutput),
        );
        if let CapabilitySupport::Supported { configuration, .. } = &mut self.text.output {
            set_support(
                &mut configuration.thinking,
                capabilities.contains(&Capability::Reasoning),
            );
        }
        Ok(())
    }

    pub fn set_effort_mapping(&mut self, mapping: EffortMapping) -> Result<(), ValidationErrors> {
        if let CapabilitySupport::Supported { configuration, .. } = &mut self.text.output {
            if let CapabilitySupport::Supported {
                configuration: thinking,
                ..
            } = &mut configuration.thinking
            {
                thinking.effort_mapping = mapping;
                if thinking
                    .default_effort
                    .is_some_and(|effort| !thinking.effort_mapping.contains_key(&effort))
                {
                    thinking.default_effort = None;
                }
            } else if !mapping.is_empty() {
                return Err(invalid_catalog(
                    "Enable thinking before setting effort levels.",
                ));
            }
        }
        Ok(())
    }

    fn set_override(&mut self, field: &str, enabled: bool) {
        if enabled {
            self.custom_fields.insert(field.into());
        } else {
            self.custom_fields.remove(field);
        }
    }
}

fn token_rate(amount: Decimal) -> Rate {
    Rate {
        amount: Some(amount),
        currency: Some("USD".into()),
        quantity: Some(1_000_000),
    }
}

fn fixed_price(amount: Decimal, cache: Option<CachePricing>) -> CapabilityPricing {
    CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(CapabilityRates::Token(
        CapabilityTokenRate {
            rate: token_rate(amount),
            cache,
        },
    )))
}

fn set_support<T: Default>(value: &mut CapabilitySupport<T>, enabled: bool) {
    if !enabled && value.is_supported() {
        *value = CapabilitySupport::Unsupported;
    } else if enabled && !value.is_supported() {
        *value = CapabilitySupport::supported(T::default(), None);
    }
}

impl ModelCatalog {
    pub fn validate_configuration(&self) -> Result<(), ValidationErrors> {
        let limits = self.token_limits();
        for (field, cap, message) in [
            (
                "input",
                limits.max_input_tokens,
                "Input limit cannot exceed the context window.",
            ),
            (
                "output",
                limits.max_output_tokens,
                "Output limit cannot exceed the context window.",
            ),
        ] {
            if limits
                .context_tokens
                .zip(cap)
                .is_some_and(|(context, cap)| cap > context)
            {
                return Err(invalid_catalog_field(field, message));
            }
        }
        if limits
            .min_output_tokens
            .zip(limits.max_output_tokens)
            .is_some_and(|(min, max)| min > max)
        {
            return Err(invalid_catalog_field(
                "output",
                "Output limit cannot be below the minimum output.",
            ));
        }
        if self.service_kind != Some(ServiceKind::Llm)
            || !self.text.input.is_supported()
            || !self.text.output.is_supported()
        {
            return Err(invalid_catalog("Choose a text-generation model."));
        }
        self.capability_fields().validate(self.billing.as_ref())?;
        Ok(())
    }
}

pub(super) fn invalid_catalog(message: &'static str) -> validify::ValidationErrors {
    let mut errors = validify::ValidationErrors::new();
    errors.add(
        validify::ValidationError::new_schema("model_configuration").with_message(message.into()),
    );
    errors
}

pub(super) fn invalid_catalog_field(
    field: &'static str,
    message: &'static str,
) -> validify::ValidationErrors {
    let mut errors = validify::ValidationErrors::new();
    let mut error = validify::ValidationError::new_field_named(field, "model_configuration")
        .with_message(message.into());
    error.append_location("limits");
    error.append_location(field);
    errors.add(error);
    errors
}

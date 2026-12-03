use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use validify::ValidationErrors;

use crate::provider::{
    BodyDefaults, CachePricing, CacheTokenRate, CapabilityPricing, CapabilityRates,
    CapabilityTokenRate, CapabilityUsagePricing, Connection, EndpointMode, EndpointRequirements,
    Headers, ModelCatalogReference, ModelLimits, Protocol, ProviderModel, Rate, RouteSelection,
    ServiceKind, capability::*,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    pub billing: Option<crate::provider::ModelBilling>,
    pub route_selection: Option<RouteSelection>,
}

impl ModelCatalog {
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
        let protocol =
            protocol.ok_or_else(|| super::invalid_catalog("Choose a text operation."))?;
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
            configuration.max_tokens =
                input.or_else(|| default?.text.input.configuration()?.max_tokens);
        }
        if let CapabilitySupport::Supported { configuration, .. } = &mut self.text.output {
            configuration.max_tokens =
                output.or_else(|| default?.text.output.configuration()?.max_tokens);
        }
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
            return Err(super::invalid_catalog(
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
            return Err(super::invalid_catalog(
                "Text models require the text capability.",
            ));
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
                return Err(super::invalid_catalog(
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

impl TryFrom<(&ModelCatalog, Protocol)> for ProviderModel {
    type Error = ValidationErrors;
    fn try_from((template, protocol): (&ModelCatalog, Protocol)) -> Result<Self, Self::Error> {
        let service_kind = template
            .service_kind
            .ok_or_else(|| super::invalid_catalog("Choose a supported text model."))?;
        let connection = template
            .connections
            .get(&protocol)
            .cloned()
            .ok_or_else(|| super::invalid_catalog("Choose a supported text operation."))?;
        let mut model =
            ProviderModel::new(template.name.clone(), service_kind, protocol, connection);
        model.display_name.clone_from(&template.display_name);
        model.description.clone_from(&template.description);
        model.template = Some(ModelCatalogReference {
            revision_id: template.revision_id,
            provider_id: template.provider_catalog_id.clone(),
            model_id: template.id.clone(),
        });
        model.headers.clone_from(&template.headers);
        model.body_defaults.clone_from(&template.body_defaults);
        model.text.clone_from(&template.text);
        model.vision.clone_from(&template.vision);
        model.pdf.clone_from(&template.pdf);
        model.audio.clone_from(&template.audio);
        model.video.clone_from(&template.video);
        model
            .image_generation
            .clone_from(&template.image_generation);
        model.tools.clone_from(&template.tools);
        model
            .structured_output
            .clone_from(&template.structured_output);
        model.search.clone_from(&template.search);
        model.limits.clone_from(&template.limits);
        model.billing.clone_from(&template.billing);
        model.route_selection.clone_from(&template.route_selection);
        Ok(model)
    }
}
impl ModelCatalog {
    pub fn validate_configuration(&self) -> Result<(), ValidationErrors> {
        let context = self.limits.context_tokens;
        for (field, cap, message) in [
            (
                "input",
                self.text.input.configuration().and_then(|v| v.max_tokens),
                "Input limit cannot exceed the context window.",
            ),
            (
                "output",
                self.text.output.configuration().and_then(|v| v.max_tokens),
                "Output limit cannot exceed the context window.",
            ),
        ] {
            if context.zip(cap).is_some_and(|(context, cap)| cap > context) {
                return Err(super::invalid_catalog_field(field, message));
            }
        }
        if self.service_kind != Some(ServiceKind::Llm)
            || !self.text.input.is_supported()
            || !self.text.output.is_supported()
        {
            return Err(super::invalid_catalog("Choose a text-generation model."));
        }
        self.capability_fields().validate(self.billing.as_ref())?;
        Ok(())
    }
}

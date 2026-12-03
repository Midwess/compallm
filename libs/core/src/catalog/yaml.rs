use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt,
    num::NonZeroU64,
    str::FromStr,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::{ModelPatch, Price, ProviderPatch, ProxyPatch};

catalog_enum!(Operation {
    Chat => "chat",
    Completion => "completion",
    Responses => "responses",
    Embedding => "embedding",
    #[serde(alias = "audio_speech")]
    Speech => "speech",
    #[serde(alias = "audio_transcription")]
    Transcription => "transcription",
    ImageGeneration => "image_generation",
    ImageEdit => "image_edit",
    ImageVariation => "image_variation",
    VideoGeneration => "video_generation",
    VideoEdit => "video_edit",
    VideoRemix => "video_remix",
    Rerank => "rerank",
    Decisions => "decisions",
    Ocr => "ocr",
    Search => "search",
    Moderation => "moderation",
    Guardrail => "guardrail",
    Evaluation => "evaluation",
    Extraction => "extraction",
    VectorStore => "vector_store",
    Realtime => "realtime",
    Live => "live",
    CountTokens => "count_tokens",
    Compaction => "compaction",
    FileStorage => "file_storage",
    Container => "container",
    ToolExecution => "tool_execution",
    Perception => "perception"
});

catalog_enum!(Capability {
    Text => "text",
    Vision => "vision",
    Pdf => "pdf",
    Audio => "audio",
    Video => "video",
    ImageGeneration => "image_generation",
    AudioGeneration => "audio_generation",
    Search => "search",
    Reasoning => "reasoning",
    ToolCall => "tool_call",
    ForcedToolChoice => "forced_tool_choice",
    StructuredOutput => "structured_output",
    Embedding => "embedding",
    PromptCaching => "prompt_caching",
    Rerank => "rerank",
    Ocr => "ocr",
    Annotation => "annotation",
    Moderation => "moderation",
    Guardrail => "guardrail",
    Evaluation => "evaluation",
    Extraction => "extraction",
    VectorStore => "vector_store",
    Storage => "storage",
    Perception => "perception",
    Decisions => "decisions",
    Citation => "citation"
});

catalog_enum!(Section {
    Authentication => "authentication",
    Connection => "connection",
    Headers => "headers",
    Models => "models",
    Capabilities => "capabilities",
    #[serde(alias = "creditConversion")]
    CreditConversion => "credit_conversion",
    Limits => "limits",
    Model => "model",
    Operations => "operations",
    Price => "price",
    Provider => "provider",
    #[serde(alias = "reportedCost")]
    ReportedCost => "reported_cost",
    Request => "request",
    Schedule => "schedule",
    #[serde(alias = "costPolicy")]
    CostPolicy => "cost_policy",
    Match => "match",
    Retry => "retry",
    Selection => "selection",
    Targets => "targets"
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity(NonZeroU64);

impl Identity {
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl FromStr for Identity {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("expected a positive unsigned integer");
        }
        text.parse()
            .map(Self)
            .map_err(|_| "expected a positive 64-bit unsigned integer")
    }
}

impl<'de> Deserialize<'de> for Identity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

impl Serialize for Identity {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.get())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reference {
    namespace: String,
    name: String,
    revision: NonZeroU64,
}

impl fmt::Display for Reference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}/{}@{}",
            self.namespace, self.name, self.revision
        )
    }
}

impl FromStr for Reference {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (scope, revision) = text.rsplit_once('@').ok_or("expected a pinned revision")?;
        let (namespace, name) = scope
            .split_once('/')
            .ok_or("expected a namespace and name")?;
        if !resource_key(namespace) || !resource_key(name) {
            return Err("invalid reference name or namespace");
        }
        Ok(Self {
            namespace: namespace.to_owned(),
            name: name.to_owned(),
            revision: revision.parse::<Identity>()?.0,
        })
    }
}

impl<'de> Deserialize<'de> for Reference {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

impl Serialize for Reference {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

fn resource_key(text: &str) -> bool {
    text.as_bytes().split_first().is_some_and(|(&first, rest)| {
        (first.is_ascii_lowercase() || first.is_ascii_digit())
            && rest
                .iter()
                .all(|&ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
    })
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    id: Identity,
    name: String,
    namespace: String,
    revision: Identity,
}

impl Metadata {
    pub const fn id(&self) -> u64 {
        self.id.get()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub const fn revision(&self) -> u64 {
        self.revision.get()
    }

    pub fn reference(&self) -> Reference {
        Reference {
            name: self.name.clone(),
            namespace: self.namespace.clone(),
            revision: self.revision.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
enum ApiVersion {
    #[serde(rename = "compallm/v1alpha1")]
    V1Alpha1,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum Document {
    Provider(Resource<ProviderPatch>),
    Model(Resource<ModelPatch>),
    Proxy(Resource<ProxyPatch>),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "T: Deserialize<'de>"))]
pub struct Resource<T> {
    #[serde(rename = "apiVersion")]
    _version: ApiVersion,
    pub metadata: Metadata,
    #[serde(rename = "use", default, deserialize_with = "present")]
    pub base: Option<Reference>,
    pub set: T,
    #[serde(default)]
    pub rules: BTreeMap<String, Rule<T>>,
    #[serde(default)]
    pub fallback: BTreeMap<Section, Vec<DefaultSource>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Rule<T> {
    Active(ActiveRule<T>),
    Remove(FalseOnly),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveRule<T> {
    pub when: String,
    #[serde(default)]
    pub priority: i32,
    pub set: T,
}

#[derive(Clone, Copy, Debug)]
pub struct FalseOnly;

impl<'de> Deserialize<'de> for FalseOnly {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if bool::deserialize(deserializer)? {
            return Err(de::Error::custom("rule shorthand only accepts false"));
        }
        Ok(Self)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DefaultSource {
    #[serde(rename = "use")]
    pub source: SourceReference,
    pub adapter: Option<String>,
    pub max_age_seconds: Option<u32>,
    #[serde(default)]
    pub estimate: bool,
    pub fields: DefaultFields,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum SourceReference {
    Provider(ProviderSource),
    Definition(Reference),
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSource {
    Provider,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum DefaultFields {
    Same(Vec<String>),
    Map(BTreeMap<String, String>),
}

pub(super) fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

pub fn parse_documents(yaml: &str) -> Result<Vec<Document>> {
    parse_yaml_documents(yaml)
}

pub fn parse_yaml_documents<T: serde::de::DeserializeOwned>(yaml: &str) -> Result<Vec<T>> {
    let mut options = serde_saphyr::Options::default();
    options.duplicate_keys = serde_saphyr::DuplicateKeyPolicy::Error;
    serde_saphyr::from_str_multiple_with_options(yaml, options).context("invalid catalog YAML")
}

pub(super) fn validate_metadata(metadata: &Metadata) -> Result<()> {
    ensure!(
        resource_key(metadata.name()) && resource_key(metadata.namespace()),
        "invalid resource namespace or name"
    );
    Ok(())
}

pub(super) fn validate_provider<'a>(
    resource: &'a Resource<ProviderPatch>,
    conditions: &mut HashSet<&'a str>,
) -> Result<()> {
    validate_provider_patch(&resource.set)?;
    validate_rules(
        resource,
        conditions,
        &[
            Section::Authentication,
            Section::Connection,
            Section::Headers,
            Section::Models,
        ],
        validate_provider_patch,
    )
}

fn validate_provider_patch(patch: &ProviderPatch) -> Result<()> {
    if let Some(url) = patch.config_url.as_ref().and_then(super::ConfigUrl::url) {
        validate_provider_url(url).context("invalid provider discovery URL")?;
    }
    if let Some(connection) = &patch.connection {
        if let Some(url) = &connection.base_url {
            validate_provider_url(url).context("invalid provider base URL")?;
        }
        ensure!(connection.timeout_ms != Some(0), "zero provider timeout");
    }
    Ok(())
}

fn validate_provider_url(value: &str) -> Result<()> {
    let url = url::Url::parse(value)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "expected an HTTP URL without credentials, query or fragment"
    );
    Ok(())
}

pub(super) fn validate_model<'a>(
    resource: &'a Resource<ModelPatch>,
    conditions: &mut HashSet<&'a str>,
) -> Result<()> {
    if let Some(capabilities) = &resource.set.capabilities {
        for (&capability, configuration) in capabilities {
            super::model::validate_capability(capability, configuration)?;
        }
    }
    validate_model_patch(&resource.set, None)?;
    validate_rules(
        resource,
        conditions,
        &[
            Section::Capabilities,
            Section::CreditConversion,
            Section::Limits,
            Section::Model,
            Section::Operations,
            Section::Price,
            Section::Provider,
            Section::ReportedCost,
            Section::Request,
            Section::Schedule,
        ],
        |patch| validate_model_patch(patch, resource.set.price.as_ref()),
    )
}

fn validate_model_patch(patch: &ModelPatch, base_price: Option<&Price>) -> Result<()> {
    if let Some(price) = &patch.price {
        price.validate(base_price)?;
    }
    if let Some(operations) = &patch.operations {
        ensure!(
            operations.iter().collect::<BTreeSet<_>>().len() == operations.len(),
            "duplicate model operation"
        );
    }
    if let Some(limits) = &patch.limits {
        limits.validate()?;
    }
    if let Some(parameters) = patch
        .request
        .as_ref()
        .and_then(|request| request.parameters.as_ref())
    {
        for (operation, parameters) in parameters {
            ensure!(
                patch
                    .operations
                    .as_ref()
                    .is_none_or(|operations| operations.contains(operation)),
                "request parameters for undeclared operation {}",
                operation.as_str()
            );
            super::parameter::validate_parameters(parameters)?;
        }
    }
    if let Some(conversion) = &patch.credit_conversion {
        ensure!(
            !conversion.amount_per_credit.value().is_zero(),
            "credit conversion must be positive"
        );
    }
    if let Some(schedules) = &patch.schedule {
        for (name, schedule) in schedules {
            ensure!(
                !name.trim().is_empty() && !schedule.timezone.trim().is_empty(),
                "invalid schedule name or timezone"
            );
            ensure!(
                !schedule.weekdays.is_empty()
                    && schedule.weekdays.iter().all(|day| (1..=7).contains(day))
                    && schedule.weekdays.iter().collect::<BTreeSet<_>>().len()
                        == schedule.weekdays.len(),
                "invalid schedule weekdays"
            );
            validate_time(&schedule.start, false)?;
            validate_time(&schedule.end, true)?;
        }
    }
    Ok(())
}

fn validate_time(text: &str, is_end: bool) -> Result<()> {
    if is_end && text == "24:00" {
        return Ok(());
    }
    let (hour, minute) = text.split_once(':').context("expected HH:MM")?;
    ensure!(
        hour.len() == 2
            && minute.len() == 2
            && hour.parse::<u8>().is_ok_and(|hour| hour < 24)
            && minute.parse::<u8>().is_ok_and(|minute| minute < 60),
        "invalid schedule time"
    );
    Ok(())
}

pub(super) fn validate_proxy<'a>(
    resource: &'a Resource<ProxyPatch>,
    conditions: &mut HashSet<&'a str>,
) -> Result<()> {
    validate_proxy_patch(&resource.set, None)?;
    validate_rules(
        resource,
        conditions,
        &[
            Section::CostPolicy,
            Section::Match,
            Section::Price,
            Section::Retry,
            Section::Selection,
            Section::Targets,
        ],
        |patch| validate_proxy_patch(patch, resource.set.price.as_ref()),
    )
}

fn validate_proxy_patch(patch: &ProxyPatch, base_price: Option<&Price>) -> Result<()> {
    ensure!(
        patch
            .targets
            .as_ref()
            .is_none_or(|targets| !targets.is_empty()),
        "proxy targets must not be empty"
    );
    if let Some(price) = &patch.price {
        price.validate(base_price)?;
    }
    Ok(())
}

fn validate_rules<'a, T>(
    resource: &'a Resource<T>,
    conditions: &mut HashSet<&'a str>,
    allowed_sections: &[Section],
    validate: impl Fn(&T) -> Result<()>,
) -> Result<()> {
    for (name, rule) in &resource.rules {
        ensure!(!name.trim().is_empty(), "empty rule name");
        if let Rule::Active(rule) = rule {
            if conditions.insert(&rule.when) {
                cel::parser::Parser::default()
                    .parse(&rule.when)
                    .map_err(|error| anyhow::anyhow!("{error}"))
                    .with_context(|| format!("invalid condition for rule {name}"))?;
            }
            validate(&rule.set).with_context(|| format!("invalid changes in rule {name}"))?;
        }
    }
    for (section, sources) in &resource.fallback {
        ensure!(
            allowed_sections.contains(section),
            "invalid default source section {}",
            section.as_str()
        );
        for source in sources {
            match source.source {
                SourceReference::Provider(_) => ensure!(
                    source
                        .adapter
                        .as_deref()
                        .is_some_and(|name| !name.trim().is_empty())
                        && source.max_age_seconds.is_some_and(|seconds| seconds > 0),
                    "provider metadata requires a named adapter and a positive maximum age"
                ),
                SourceReference::Definition(_) => ensure!(
                    source.adapter.is_none() && source.max_age_seconds.is_none(),
                    "catalog defaults do not take a metadata adapter or maximum age"
                ),
            }
        }
    }
    Ok(())
}

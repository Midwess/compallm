use std::{borrow::Cow, collections::BTreeMap, fmt, num::NonZeroU64, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::catalog::{Meter, ModelPatch, ProviderPatch, ProxyPatch};

use super::validations::resource_key;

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

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    id: Identity,
    #[serde(deserialize_with = "deserialize_resource_key")]
    name: String,
    #[serde(deserialize_with = "deserialize_resource_key")]
    namespace: String,
    revision: Identity,
}

fn deserialize_resource_key<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let key = String::deserialize(deserializer)?;
    if !resource_key(&key) {
        return Err(de::Error::custom("invalid resource namespace or name"));
    }
    Ok(key)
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

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
enum ApiVersion {
    #[serde(rename = "compallm/v1alpha1")]
    V1Alpha1,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind")]
pub(super) enum Document<'a> {
    Provider(Cow<'a, Resource<ProviderPatch>>),
    Model(Cow<'a, Resource<ModelPatch>>),
    Proxy(Cow<'a, Resource<ProxyPatch>>),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de>", serialize = "T: Serialize")
)]
pub struct Resource<T> {
    #[serde(rename = "apiVersion")]
    version: ApiVersion,
    pub metadata: Metadata,
    #[serde(
        rename = "use",
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub base: Option<Reference>,
    pub set: T,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, Rule<T>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fallback: BTreeMap<Section, Vec<DefaultSource>>,
    #[serde(skip)]
    authored: Option<Box<Self>>,
}

impl<T> Resource<T> {
    pub fn authored(&self) -> &Self {
        self.authored.as_deref().unwrap_or(self)
    }

    pub(super) fn patches(&self) -> impl Iterator<Item = &T> {
        std::iter::once(&self.set).chain(self.rules.values().filter_map(|rule| match rule {
            Rule::Active(rule) => Some(&rule.set),
            Rule::Remove(_) => None,
        }))
    }

    pub(super) fn preserve_authored(&mut self)
    where
        T: Clone,
    {
        if self.authored.is_none()
            && (self.base.is_some()
                || self
                    .rules
                    .values()
                    .any(|rule| matches!(rule, Rule::Remove(_))))
        {
            self.authored = Some(Box::new(self.clone()));
        }
    }
}

impl<T: Serialize> Resource<T> {
    pub fn authored_changes(&self) -> serde_json::Result<serde_json::Value> {
        #[derive(Serialize)]
        struct Changes<'a, T> {
            set: &'a T,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            rules: &'a BTreeMap<String, Rule<T>>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            fallback: &'a BTreeMap<Section, Vec<DefaultSource>>,
        }
        serde_json::to_value(Changes {
            set: &self.set,
            rules: &self.rules,
            fallback: &self.fallback,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Rule<T> {
    Active(ActiveRule<T>),
    Remove(FalseOnly),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveRule<T> {
    pub when: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_price_rates: Vec<Meter>,
    pub set: T,
}

#[derive(Clone, Copy, Debug)]
pub struct FalseOnly;

impl Serialize for FalseOnly {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(false)
    }
}

impl<'de> Deserialize<'de> for FalseOnly {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if bool::deserialize(deserializer)? {
            return Err(de::Error::custom("rule shorthand only accepts false"));
        }
        Ok(Self)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DefaultSource {
    #[serde(rename = "use")]
    pub source: SourceReference,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_age_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimate: bool,
    pub fields: DefaultFields,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SourceReference {
    Provider(ProviderSource),
    Definition(Reference),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSource {
    Provider,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum DefaultFields {
    Same(Vec<String>),
    Map(BTreeMap<String, String>),
}

pub(in crate::catalog) fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

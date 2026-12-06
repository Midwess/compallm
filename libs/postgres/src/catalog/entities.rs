use sea_orm::entity::prelude::*;
use sea_orm::{DeriveValueType, TryFromU64};

#[derive(Clone, Debug, PartialEq, Eq, Hash, DeriveValueType)]
pub struct CatalogId(pub BigDecimal);

impl TryFromU64 for CatalogId {
    fn try_from_u64(value: u64) -> Result<Self, DbErr> {
        Ok(Self(BigDecimal::from(value)))
    }
}

impl From<BigDecimal> for CatalogId {
    fn from(value: BigDecimal) -> Self {
        Self(value)
    }
}

impl From<CatalogId> for BigDecimal {
    fn from(value: CatalogId) -> Self {
        value.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "operation")]
pub enum Operation {
    #[sea_orm(string_value = "chat")]
    Chat,
    #[sea_orm(string_value = "completion")]
    Completion,
    #[sea_orm(string_value = "responses")]
    Responses,
    #[sea_orm(string_value = "embedding")]
    Embedding,
    #[sea_orm(string_value = "speech")]
    Speech,
    #[sea_orm(string_value = "transcription")]
    Transcription,
    #[sea_orm(string_value = "image_generation")]
    ImageGeneration,
    #[sea_orm(string_value = "image_edit")]
    ImageEdit,
    #[sea_orm(string_value = "image_variation")]
    ImageVariation,
    #[sea_orm(string_value = "video_generation")]
    VideoGeneration,
    #[sea_orm(string_value = "video_edit")]
    VideoEdit,
    #[sea_orm(string_value = "video_remix")]
    VideoRemix,
    #[sea_orm(string_value = "rerank")]
    Rerank,
    #[sea_orm(string_value = "decisions")]
    Decisions,
    #[sea_orm(string_value = "ocr")]
    Ocr,
    #[sea_orm(string_value = "search")]
    Search,
    #[sea_orm(string_value = "moderation")]
    Moderation,
    #[sea_orm(string_value = "guardrail")]
    Guardrail,
    #[sea_orm(string_value = "evaluation")]
    Evaluation,
    #[sea_orm(string_value = "extraction")]
    Extraction,
    #[sea_orm(string_value = "vector_store")]
    VectorStore,
    #[sea_orm(string_value = "realtime")]
    Realtime,
    #[sea_orm(string_value = "live")]
    Live,
    #[sea_orm(string_value = "count_tokens")]
    CountTokens,
    #[sea_orm(string_value = "compaction")]
    Compaction,
    #[sea_orm(string_value = "file_storage")]
    FileStorage,
    #[sea_orm(string_value = "container")]
    Container,
    #[sea_orm(string_value = "tool_execution")]
    ToolExecution,
    #[sea_orm(string_value = "perception")]
    Perception,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "service_kind")]
pub enum ServiceKind {
    #[sea_orm(string_value = "llm")]
    Llm,
    #[sea_orm(string_value = "image")]
    Image,
    #[sea_orm(string_value = "video")]
    Video,
    #[sea_orm(string_value = "embedding")]
    Embedding,
    #[sea_orm(string_value = "tts")]
    Tts,
    #[sea_orm(string_value = "stt")]
    Stt,
    #[sea_orm(string_value = "audio")]
    Audio,
    #[sea_orm(string_value = "rerank")]
    Rerank,
    #[sea_orm(string_value = "search")]
    Search,
    #[sea_orm(string_value = "ocr")]
    Ocr,
    #[sea_orm(string_value = "moderation")]
    Moderation,
    #[sea_orm(string_value = "guardrail")]
    Guardrail,
    #[sea_orm(string_value = "evaluation")]
    Evaluation,
    #[sea_orm(string_value = "extraction")]
    Extraction,
    #[sea_orm(string_value = "perception")]
    Perception,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "capability")]
pub enum Capability {
    #[sea_orm(string_value = "text")]
    Text,
    #[sea_orm(string_value = "token_limits")]
    TokenLimits,
    #[sea_orm(string_value = "vision")]
    Vision,
    #[sea_orm(string_value = "pdf")]
    Pdf,
    #[sea_orm(string_value = "audio")]
    Audio,
    #[sea_orm(string_value = "video")]
    Video,
    #[sea_orm(string_value = "image_generation")]
    ImageGeneration,
    #[sea_orm(string_value = "audio_generation")]
    AudioGeneration,
    #[sea_orm(string_value = "search")]
    Search,
    #[sea_orm(string_value = "reasoning")]
    Reasoning,
    #[sea_orm(string_value = "tool_call")]
    ToolCall,
    #[sea_orm(string_value = "forced_tool_choice")]
    ForcedToolChoice,
    #[sea_orm(string_value = "structured_output")]
    StructuredOutput,
    #[sea_orm(string_value = "embedding")]
    Embedding,
    #[sea_orm(string_value = "prompt_caching")]
    PromptCaching,
    #[sea_orm(string_value = "rerank")]
    Rerank,
    #[sea_orm(string_value = "ocr")]
    Ocr,
    #[sea_orm(string_value = "annotation")]
    Annotation,
    #[sea_orm(string_value = "moderation")]
    Moderation,
    #[sea_orm(string_value = "guardrail")]
    Guardrail,
    #[sea_orm(string_value = "evaluation")]
    Evaluation,
    #[sea_orm(string_value = "extraction")]
    Extraction,
    #[sea_orm(string_value = "vector_store")]
    VectorStore,
    #[sea_orm(string_value = "storage")]
    Storage,
    #[sea_orm(string_value = "perception")]
    Perception,
    #[sea_orm(string_value = "decisions")]
    Decisions,
    #[sea_orm(string_value = "citation")]
    Citation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "usage_meter")]
pub enum UsageMeter {
    #[sea_orm(string_value = "content_filter_images")]
    ContentFilterImages,
    #[sea_orm(string_value = "content_filter_text_units")]
    ContentFilterTextUnits,
    #[sea_orm(string_value = "contextual_grounding_units")]
    ContextualGroundingUnits,
    #[sea_orm(string_value = "denied_topic_units")]
    DeniedTopicUnits,
    #[sea_orm(string_value = "sensitive_information_units")]
    SensitiveInformationUnits,
    #[sea_orm(string_value = "guardrail_regex_checks")]
    GuardrailRegexChecks,
    #[sea_orm(string_value = "guardrail_word_checks")]
    GuardrailWordChecks,
    #[sea_orm(string_value = "prompt_attack_units")]
    PromptAttackUnits,
    #[sea_orm(string_value = "annotation_pages")]
    AnnotationPages,
    #[sea_orm(string_value = "automated_reasoning_units")]
    AutomatedReasoningUnits,
    #[sea_orm(string_value = "cache_read_audio_tokens")]
    CacheReadAudioTokens,
    #[sea_orm(string_value = "cache_read_image_tokens")]
    CacheReadImageTokens,
    #[sea_orm(string_value = "cache_read_tokens")]
    CacheReadTokens,
    #[sea_orm(string_value = "cache_write_audio_tokens")]
    CacheWriteAudioTokens,
    #[sea_orm(string_value = "cache_write_tokens")]
    CacheWriteTokens,
    #[sea_orm(string_value = "citation_tokens")]
    CitationTokens,
    #[sea_orm(string_value = "edited_images")]
    EditedImages,
    #[sea_orm(string_value = "input_audio_tokens")]
    InputAudioTokens,
    #[sea_orm(string_value = "input_characters")]
    InputCharacters,
    #[sea_orm(string_value = "input_duration_ms")]
    InputDurationMs,
    #[sea_orm(string_value = "input_image_tokens")]
    InputImageTokens,
    #[sea_orm(string_value = "input_images")]
    InputImages,
    #[sea_orm(string_value = "input_megapixels")]
    InputMegapixels,
    #[sea_orm(string_value = "input_pixels")]
    InputPixels,
    #[sea_orm(string_value = "input_tokens")]
    InputTokens,
    #[sea_orm(string_value = "input_video_duration_ms")]
    InputVideoDurationMs,
    #[sea_orm(string_value = "input_video_tokens")]
    InputVideoTokens,
    #[sea_orm(string_value = "maps_queries")]
    MapsQueries,
    #[sea_orm(string_value = "non_reasoning_output_tokens")]
    NonReasoningOutputTokens,
    #[sea_orm(string_value = "ocr_credits")]
    OcrCredits,
    #[sea_orm(string_value = "ocr_pages")]
    OcrPages,
    #[sea_orm(string_value = "output_audio_duration_ms")]
    OutputAudioDurationMs,
    #[sea_orm(string_value = "output_audio_tokens")]
    OutputAudioTokens,
    #[sea_orm(string_value = "output_duration_ms")]
    OutputDurationMs,
    #[sea_orm(string_value = "output_image_tokens")]
    OutputImageTokens,
    #[sea_orm(string_value = "output_images")]
    OutputImages,
    #[sea_orm(string_value = "output_megapixel_steps")]
    OutputMegapixelSteps,
    #[sea_orm(string_value = "output_megapixels")]
    OutputMegapixels,
    #[sea_orm(string_value = "output_pixels")]
    OutputPixels,
    #[sea_orm(string_value = "output_tokens")]
    OutputTokens,
    #[sea_orm(string_value = "output_video_tokens")]
    OutputVideoTokens,
    #[sea_orm(string_value = "output_videos")]
    OutputVideos,
    #[sea_orm(string_value = "processed_megapixels")]
    ProcessedMegapixels,
    #[sea_orm(string_value = "provider_requests")]
    ProviderRequests,
    #[sea_orm(string_value = "reasoning_tokens")]
    ReasoningTokens,
    #[sea_orm(string_value = "rerank_queries")]
    RerankQueries,
    #[sea_orm(string_value = "search_queries")]
    SearchQueries,
    #[sea_orm(string_value = "uncached_input_tokens")]
    UncachedInputTokens,
    #[sea_orm(string_value = "vector_queries")]
    VectorQueries,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "billing_unit")]
pub enum BillingUnit {
    #[sea_orm(string_value = "token")]
    Token,
    #[sea_orm(string_value = "character")]
    Character,
    #[sea_orm(string_value = "millisecond")]
    Millisecond,
    #[sea_orm(string_value = "image")]
    Image,
    #[sea_orm(string_value = "pixel")]
    Pixel,
    #[sea_orm(string_value = "megapixel")]
    Megapixel,
    #[sea_orm(string_value = "megapixel_step")]
    MegapixelStep,
    #[sea_orm(string_value = "video")]
    Video,
    #[sea_orm(string_value = "request")]
    Request,
    #[sea_orm(string_value = "query")]
    Query,
    #[sea_orm(string_value = "page")]
    Page,
    #[sea_orm(string_value = "policy_unit")]
    PolicyUnit,
    #[sea_orm(string_value = "credit")]
    Credit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "currency_code")]
pub enum CurrencyCode {
    #[sea_orm(string_value = "USD")]
    Usd,
    #[sea_orm(string_value = "CNY")]
    Cny,
    #[sea_orm(string_value = "INR")]
    Inr,
    #[sea_orm(string_value = "chatgpt_credit")]
    ChatgptCredit,
    #[sea_orm(string_value = "databricks_dbu")]
    DatabricksDbu,
}

impl CurrencyCode {
    pub const fn is_fiat(self) -> bool {
        matches!(self, Self::Usd | Self::Cny | Self::Inr)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "fallback_section")]
pub enum FallbackSection {
    #[sea_orm(string_value = "authentication")]
    Authentication,
    #[sea_orm(string_value = "connection")]
    Connection,
    #[sea_orm(string_value = "headers")]
    Headers,
    #[sea_orm(string_value = "models")]
    Models,
    #[sea_orm(string_value = "capabilities")]
    Capabilities,
    #[sea_orm(string_value = "limits")]
    Limits,
    #[sea_orm(string_value = "model")]
    Model,
    #[sea_orm(string_value = "operations")]
    Operations,
    #[sea_orm(string_value = "price")]
    Price,
    #[sea_orm(string_value = "provider")]
    Provider,
    #[sea_orm(string_value = "reported_cost")]
    ReportedCost,
    #[sea_orm(string_value = "request")]
    Request,
    #[sea_orm(string_value = "schedule")]
    Schedule,
    #[sea_orm(string_value = "cost_policy")]
    CostPolicy,
    #[sea_orm(string_value = "match")]
    Match,
    #[sea_orm(string_value = "retry")]
    Retry,
    #[sea_orm(string_value = "selection")]
    Selection,
    #[sea_orm(string_value = "targets")]
    Targets,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(
    rs_type = "String",
    db_type = "Enum",
    enum_name = "fallback_source_kind"
)]
pub enum FallbackSourceKind {
    #[sea_orm(string_value = "definition")]
    Definition,
    #[sea_orm(string_value = "price_book")]
    PriceBook,
    #[sea_orm(string_value = "provider_metadata")]
    ProviderMetadata,
}

pub(crate) mod source {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "catalog_sources")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: CatalogId,
        pub name: String,
        pub details: Json,
        pub notes: Option<String>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod provider {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "catalog_providers")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: CatalogId,
        pub resource_id: BigDecimal,
        pub namespace: String,
        pub resource_key: String,
        pub revision: BigDecimal,
        pub set_fields: Vec<String>,
        pub use_id: Option<BigDecimal>,
        pub definition: Option<Json>,
        pub organization_id: Option<i64>,
        pub user_id: Option<i64>,
        pub based_on_id: Option<BigDecimal>,
        pub name: String,
        pub description: Option<String>,
        pub logo_url: Option<String>,
        pub connection: Json,
        pub config_url: Option<String>,
        pub headers: Json,
        pub authentication_options: Json,
        pub source_id: Option<BigDecimal>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod model {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "catalog_models")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: CatalogId,
        pub resource_id: BigDecimal,
        pub namespace: String,
        pub resource_key: String,
        pub revision: BigDecimal,
        pub set_fields: Vec<String>,
        pub use_id: Option<BigDecimal>,
        pub definition: Option<Json>,
        pub organization_id: Option<i64>,
        pub user_id: Option<i64>,
        pub based_on_id: Option<BigDecimal>,
        pub provider_id: BigDecimal,
        pub listed: bool,
        pub upstream_model_id: String,
        pub display_name: Option<String>,
        pub description: Option<String>,
        pub service_kind: Option<ServiceKind>,
        pub operations: Option<Vec<Operation>>,
        pub schedules: Option<Json>,
        pub reported_cost_adapter: Option<String>,
        pub connections: Json,
        pub headers: Json,
        pub body_defaults: Json,
        pub request_parameters: Json,
        pub price_book_id: Option<BigDecimal>,
        pub source_id: Option<BigDecimal>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod capability {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "model_capabilities")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub model_id: CatalogId,
        #[sea_orm(primary_key, auto_increment = false)]
        pub capability: Capability,
        pub configuration: Json,
        pub context_window: Option<i64>,
        pub max_input_tokens: Option<i64>,
        pub max_output_tokens: Option<i64>,
        pub min_output_tokens: Option<i64>,
        pub min_thinking_tokens: Option<i64>,
        pub max_thinking_tokens: Option<i64>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod price_book {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "price_books")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: CatalogId,
        pub name: String,
        pub organization_id: Option<i64>,
        pub user_id: Option<i64>,
        pub explicit_unknown: bool,
        pub source_id: Option<BigDecimal>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod rate {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "price_rates")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: CatalogId,
        pub price_book_id: BigDecimal,
        pub meter: UsageMeter,
        pub amount: Option<BigDecimal>,
        pub per_quantity: Option<BigDecimal>,
        pub unit: BillingUnit,
        pub currency: Option<CurrencyCode>,
        pub estimate: bool,
        pub source_id: Option<BigDecimal>,
        pub note: Option<String>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod rule {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "rules")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: CatalogId,
        pub catalog_provider_id: Option<BigDecimal>,
        pub catalog_model_id: Option<BigDecimal>,
        pub facing_model_revision_id: Option<i64>,
        pub name: String,
        pub priority: i32,
        pub when_cel: String,
        pub router_id: Option<i64>,
        pub then_changes: Json,
        pub then_price_book_id: Option<BigDecimal>,
        pub remove_price_rates: Vec<UsageMeter>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod default_source {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "default_sources")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: CatalogId,
        pub catalog_provider_id: Option<BigDecimal>,
        pub catalog_model_id: Option<BigDecimal>,
        pub facing_model_revision_id: Option<i64>,
        pub price_book_id: Option<BigDecimal>,
        pub section: FallbackSection,
        pub position: i32,
        pub kind: FallbackSourceKind,
        pub source_catalog_provider_id: Option<BigDecimal>,
        pub source_catalog_model_id: Option<BigDecimal>,
        pub source_facing_model_revision_id: Option<i64>,
        pub source_price_book_id: Option<BigDecimal>,
        pub fields: Option<Vec<String>>,
        pub source_fields: Option<Vec<String>>,
        pub adapter: Option<String>,
        pub max_age_seconds: Option<i32>,
        pub estimate: bool,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

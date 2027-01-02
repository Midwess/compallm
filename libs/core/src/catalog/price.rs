use std::{collections::BTreeMap, fmt, str::FromStr};

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::yaml::present;

catalog_enum!(Meter {
    ContentFilterImages => "content_filter_images",
    ContentFilterTextUnits => "content_filter_text_units",
    ContextualGroundingUnits => "contextual_grounding_units",
    DeniedTopicUnits => "denied_topic_units",
    SensitiveInformationUnits => "sensitive_information_units",
    GuardrailRegexChecks => "guardrail_regex_checks",
    GuardrailWordChecks => "guardrail_word_checks",
    PromptAttackUnits => "prompt_attack_units",
    AnnotationPages => "annotation_pages",
    AutomatedReasoningUnits => "automated_reasoning_units",
    CacheReadAudioTokens => "cache_read_audio_tokens",
    CacheReadImageTokens => "cache_read_image_tokens",
    CacheReadTokens => "cache_read_tokens",
    CacheWriteAudioTokens => "cache_write_audio_tokens",
    CacheWriteTokens => "cache_write_tokens",
    CitationTokens => "citation_tokens",
    EditedImages => "edited_images",
    InputAudioTokens => "input_audio_tokens",
    InputCharacters => "input_characters",
    InputDurationMs => "input_duration_ms",
    InputImageTokens => "input_image_tokens",
    InputImages => "input_images",
    InputMegapixels => "input_megapixels",
    InputPixels => "input_pixels",
    InputTokens => "input_tokens",
    InputVideoDurationMs => "input_video_duration_ms",
    InputVideoTokens => "input_video_tokens",
    MapsQueries => "maps_queries",
    NonReasoningOutputTokens => "non_reasoning_output_tokens",
    OcrCredits => "ocr_credits",
    OcrPages => "ocr_pages",
    OutputAudioDurationMs => "output_audio_duration_ms",
    OutputAudioTokens => "output_audio_tokens",
    OutputDurationMs => "output_duration_ms",
    OutputImageTokens => "output_image_tokens",
    OutputImages => "output_images",
    OutputMegapixelSteps => "output_megapixel_steps",
    OutputMegapixels => "output_megapixels",
    OutputPixels => "output_pixels",
    OutputTokens => "output_tokens",
    OutputVideoTokens => "output_video_tokens",
    OutputVideos => "output_videos",
    ProcessedMegapixels => "processed_megapixels",
    ProviderRequests => "provider_requests",
    ReasoningTokens => "reasoning_tokens",
    RerankQueries => "rerank_queries",
    SearchQueries => "search_queries",
    UncachedInputTokens => "uncached_input_tokens",
    VectorQueries => "vector_queries"
});

catalog_enum!(Unit {
    Token => "token",
    Character => "character",
    Millisecond => "millisecond",
    Image => "image",
    Pixel => "pixel",
    Megapixel => "megapixel",
    MegapixelStep => "megapixel_step",
    Video => "video",
    Request => "request",
    Query => "query",
    Page => "page",
    PolicyUnit => "policy_unit",
    Credit => "credit"
});

impl Meter {
    pub const fn unit(self) -> Unit {
        match self {
            Self::AnnotationPages | Self::OcrPages => Unit::Page,
            Self::AutomatedReasoningUnits
            | Self::ContentFilterTextUnits
            | Self::ContextualGroundingUnits
            | Self::DeniedTopicUnits
            | Self::PromptAttackUnits
            | Self::SensitiveInformationUnits => Unit::PolicyUnit,
            Self::CacheReadTokens
            | Self::CacheReadAudioTokens
            | Self::CacheReadImageTokens
            | Self::CacheWriteAudioTokens
            | Self::CacheWriteTokens
            | Self::CitationTokens
            | Self::InputAudioTokens
            | Self::InputImageTokens
            | Self::InputTokens
            | Self::InputVideoTokens
            | Self::NonReasoningOutputTokens
            | Self::OutputAudioTokens
            | Self::OutputImageTokens
            | Self::OutputTokens
            | Self::OutputVideoTokens
            | Self::ReasoningTokens
            | Self::UncachedInputTokens => Unit::Token,
            Self::GuardrailRegexChecks | Self::GuardrailWordChecks | Self::ProviderRequests => {
                Unit::Request
            }
            Self::ContentFilterImages
            | Self::EditedImages
            | Self::InputImages
            | Self::OutputImages => Unit::Image,
            Self::InputDurationMs
            | Self::InputVideoDurationMs
            | Self::OutputAudioDurationMs
            | Self::OutputDurationMs => Unit::Millisecond,
            Self::InputPixels | Self::OutputPixels => Unit::Pixel,
            Self::InputMegapixels | Self::OutputMegapixels | Self::ProcessedMegapixels => {
                Unit::Megapixel
            }
            Self::OutputMegapixelSteps => Unit::MegapixelStep,
            Self::InputCharacters => Unit::Character,
            Self::MapsQueries | Self::RerankQueries | Self::SearchQueries | Self::VectorQueries => {
                Unit::Query
            }
            Self::OcrCredits => Unit::Credit,
            Self::OutputVideos => Unit::Video,
        }
    }
}

catalog_enum!(Currency {
    Usd => "USD",
    Cny => "CNY",
    Inr => "INR",
    ChatgptCredit => "chatgpt_credit",
    DatabricksDbu => "databricks_dbu"
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExactDecimal(Decimal);

impl ExactDecimal {
    pub const fn value(self) -> Decimal {
        self.0
    }
}

impl fmt::Display for ExactDecimal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl FromStr for ExactDecimal {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (integer, fraction) = value
            .split_once('.')
            .map_or((value, None), |(integer, fraction)| {
                (integer, Some(fraction))
            });
        if integer.is_empty()
            || (integer.len() > 1 && integer.starts_with('0'))
            || !integer.bytes().all(|byte| byte.is_ascii_digit())
            || fraction.is_some_and(|digits| {
                digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return Err("expected an unsigned decimal string");
        }
        Decimal::from_str_exact(value)
            .map(Self)
            .map_err(|_| "decimal does not fit exactly")
    }
}

impl<'de> Deserialize<'de> for ExactDecimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

impl Serialize for ExactDecimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unknown {
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Price {
    Unknown(Unknown),
    Rates(BTreeMap<Meter, Rate>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Rate {
    Unknown(Unknown),
    Metered(MeteredRate),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeteredRate {
    pub amount: ExactDecimal,
    pub per: Quantity,
    pub currency: Currency,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimate: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub source: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quantity {
    pub quantity: ExactDecimal,
    pub unit: Unit,
}

/// Token rates, with separate cache-write rates for longer lifetimes.
///
/// Cached tokens without their own rate cost the same as ordinary input. A longer cache write
/// without its own rate costs the same as other cache writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenPrice {
    /// Its cache-write rate covers the default lifetime of the provider.
    pub base: Price,
    pub cache_write_1h: Option<Rate>,
    pub cache_write_12h: Option<Rate>,
}

/// Token prices of a model, which can depend on the size of the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenPriceSchedule {
    base: TokenPrice,
    /// Sorted from the smallest prompts to the largest.
    bands: Vec<PromptBand>,
}

/// Rates that replace the base rates for prompts of a certain size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptBand {
    pub min_input_tokens: u64,
    /// Inclusive, like the minimum.
    pub max_input_tokens: Option<u64>,
    pub price: TokenPrice,
}

impl TokenPriceSchedule {
    /// Of two bands with the same minimum, the later one wins.
    pub fn new(base: TokenPrice, mut bands: Vec<PromptBand>) -> Self {
        bands.sort_by_key(|band| band.min_input_tokens);
        Self { base, bands }
    }

    /// Returns the price of every token in a request with this many input tokens.
    ///
    /// Each rate comes from the highest band that lists it, so a rate that no matching band
    /// lists keeps its base value.
    pub fn at(&self, input_tokens: u64) -> TokenPrice {
        let mut price = self.base.clone();
        let matching = self.bands.iter().filter(|band| {
            band.min_input_tokens <= input_tokens
                && band.max_input_tokens.is_none_or(|max| input_tokens <= max)
        });
        for band in matching {
            price.replace_with(&band.price);
        }
        price
    }
}

impl TokenPrice {
    fn replace_with(&mut self, other: &Self) {
        if let Price::Rates(rates) = &other.base {
            match &mut self.base {
                Price::Rates(current) => {
                    current.extend(rates.iter().map(|(meter, rate)| (*meter, rate.clone())));
                }
                unknown => *unknown = other.base.clone(),
            }
        }
        for (current, rate) in [
            (&mut self.cache_write_1h, &other.cache_write_1h),
            (&mut self.cache_write_12h, &other.cache_write_12h),
        ] {
            if rate.is_some() {
                current.clone_from(rate);
            }
        }
    }
}

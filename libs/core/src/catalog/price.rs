use std::{collections::BTreeMap, fmt, str::FromStr};

use anyhow::{Result, ensure};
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
    CodeSessionsStarted => "code_sessions_started",
    ContentPolicyUnits => "content_policy_units",
    DecisionRequests => "decision_requests",
    DocumentTokens => "document_tokens",
    EditedImages => "edited_images",
    EvaluationUnits => "evaluation_units",
    ExtractionPages => "extraction_pages",
    InputAudioTokens => "input_audio_tokens",
    InputCharacters => "input_characters",
    InputDurationMs => "input_duration_ms",
    InputImageTokens => "input_image_tokens",
    InputImages => "input_images",
    InputMegapixels => "input_megapixels",
    InputPixels => "input_pixels",
    InputTokens => "input_tokens",
    InputUtf8Bytes => "input_utf8_bytes",
    InputVideoDurationMs => "input_video_duration_ms",
    InputVideoTokens => "input_video_tokens",
    MapsQueries => "maps_queries",
    ModerationRequests => "moderation_requests",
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
    PerceptionRequests => "perception_requests",
    ProcessedMegapixels => "processed_megapixels",
    ProviderRequests => "provider_requests",
    ReasoningTokens => "reasoning_tokens",
    RerankQueries => "rerank_queries",
    SearchQueries => "search_queries",
    StoredGbDays => "stored_gb_days",
    UncachedInputTokens => "uncached_input_tokens",
    VectorQueries => "vector_queries"
});

catalog_enum!(Unit {
    Token => "token",
    Character => "character",
    Byte => "byte",
    Millisecond => "millisecond",
    Second => "second",
    Image => "image",
    Pixel => "pixel",
    Megapixel => "megapixel",
    MegapixelStep => "megapixel_step",
    Video => "video",
    Request => "request",
    Query => "query",
    Page => "page",
    Session => "session",
    PolicyUnit => "policy_unit",
    EvaluationUnit => "evaluation_unit",
    GigabyteDay => "gigabyte_day",
    Credit => "credit",
    ProviderUnit => "provider_unit"
});

impl Meter {
    pub const fn fixed_unit(self) -> Option<Unit> {
        match self {
            Self::AnnotationPages | Self::ExtractionPages | Self::OcrPages => Some(Unit::Page),
            Self::AutomatedReasoningUnits
            | Self::ContentFilterTextUnits
            | Self::ContentPolicyUnits
            | Self::ContextualGroundingUnits
            | Self::DeniedTopicUnits
            | Self::PromptAttackUnits
            | Self::SensitiveInformationUnits => Some(Unit::PolicyUnit),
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
            | Self::UncachedInputTokens => Some(Unit::Token),
            Self::CodeSessionsStarted => Some(Unit::Session),
            Self::DecisionRequests
            | Self::GuardrailRegexChecks
            | Self::GuardrailWordChecks
            | Self::ModerationRequests
            | Self::ProviderRequests => Some(Unit::Request),
            Self::ContentFilterImages
            | Self::EditedImages
            | Self::InputImages
            | Self::OutputImages => Some(Unit::Image),
            Self::EvaluationUnits => Some(Unit::EvaluationUnit),
            Self::InputDurationMs
            | Self::InputVideoDurationMs
            | Self::OutputAudioDurationMs
            | Self::OutputDurationMs => Some(Unit::Millisecond),
            Self::InputPixels | Self::OutputPixels => Some(Unit::Pixel),
            Self::InputMegapixels | Self::OutputMegapixels | Self::ProcessedMegapixels => {
                Some(Unit::Megapixel)
            }
            Self::OutputMegapixelSteps => Some(Unit::MegapixelStep),
            Self::InputCharacters => Some(Unit::Character),
            Self::InputUtf8Bytes => Some(Unit::Byte),
            Self::MapsQueries | Self::RerankQueries | Self::SearchQueries | Self::VectorQueries => {
                Some(Unit::Query)
            }
            Self::OcrCredits => Some(Unit::Credit),
            Self::OutputVideos => Some(Unit::Video),
            Self::StoredGbDays => Some(Unit::GigabyteDay),
            Self::DocumentTokens | Self::PerceptionRequests => None,
        }
    }
}

catalog_enum!(CreditUnit {
    ChatgptCredit => "chatgpt_credit",
    DatabricksDbu => "databricks_dbu",
    ReductoCredit => "reducto_credit"
});

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Currency(String);

impl Currency {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Currency {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        const CODES: &str = concat!(
            " AED AFN ALL AMD AOA ARS AUD AWG AZN BAM BBD BDT BHD BIF BMD BND BOB BOV BRL BSD BTN BWP BYN BZD",
            " CAD CDF CHE CHF CHW CLF CLP CNY COP COU CRC CUP CVE CZK DJF DKK DOP DZD EGP ERN ETB EUR FJD FKP GBP GEL GHS GIP GMD GNF GTQ GYD",
            " HKD HNL HTG HUF IDR ILS INR IQD IRR ISK JMD JOD JPY KES KGS KHR KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD LSL LYD MAD MDL MGA MKD MMK MNT MOP MRU MUR MVR MWK MXN MXV MYR MZN",
            " NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP PKR PLN PYG QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD SHP SLE SOS SRD SSP STN SVC SYP SZL",
            " THB TJS TMT TND TOP TRY TTD TZS UAH UGX USD USN UYI UYU UYW UZS VED VES VND VUV WST XAD XAF XAG XAU XBA XBB XBC XBD XCD XCG XDR XOF XPD XPF XPT XSU XUA YER ZAR ZMW ZWG ",
        );
        if value.len() == 3
            && value.bytes().all(|byte| byte.is_ascii_uppercase())
            && CODES.contains(&format!(" {value} "))
        {
            return Ok(Self(value));
        }
        Err("unknown currency code")
    }
}

impl From<Currency> for String {
    fn from(value: Currency) -> Self {
        value.0
    }
}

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
    Covered(CoveredRate),
    Metered(MeteredRate),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CoveredRate {
    pub covered_by: Meter,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeteredRate {
    pub amount: ExactDecimal,
    pub per: Quantity,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub currency: Option<Currency>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub credit_unit: Option<CreditUnit>,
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

impl Price {
    pub(super) fn validate(&self, base: Option<&Self>) -> Result<()> {
        let Self::Rates(rates) = self else {
            return Ok(());
        };
        let base = match base {
            Some(Self::Rates(base)) => Some(base),
            _ => None,
        };
        for (&meter, rate) in rates {
            match rate {
                Rate::Metered(rate) => {
                    ensure!(
                        !rate.per.quantity.value().is_zero(),
                        "rate per {} must be positive",
                        meter.as_str()
                    );
                    ensure!(
                        rate.currency.is_some() != rate.credit_unit.is_some(),
                        "{} requires exactly one denomination",
                        meter.as_str()
                    );
                    ensure!(
                        meter.fixed_unit().is_none_or(|unit| unit == rate.per.unit),
                        "incompatible unit for {}",
                        meter.as_str()
                    );
                }
                Rate::Covered(rate) => {
                    let mut current = rate.covered_by;
                    let mut visited = std::collections::BTreeSet::from([meter]);
                    loop {
                        ensure!(visited.insert(current), "cycle in covered rates");
                        let referenced = rates.get(&current).or_else(|| base?.get(&current));
                        match referenced {
                            Some(Rate::Covered(rate)) => current = rate.covered_by,
                            Some(Rate::Metered(_)) => break,
                            _ => anyhow::bail!("missing priced rate for {}", current.as_str()),
                        }
                    }
                }
                Rate::Unknown(_) => {}
            }
        }
        Ok(())
    }
}

use compallm_core::catalog::{MeteredRate, Price, Rate, TokenPrice};

/// The price that applied when the request ran.
#[derive(Clone, PartialEq, prost::Message)]
pub struct PriceSnapshot {
    /// Empty if the price is unknown.
    #[prost(message, repeated, tag = "1")]
    pub rates: Vec<RateSnapshot>,
    /// Rate of cache writes kept for one hour. Absent if the base rate applied.
    #[prost(message, optional, tag = "2")]
    pub cache_write_1h: Option<MeteredRateSnapshot>,
    /// Rate of cache writes kept for 12 hours. Absent if the base rate applied.
    #[prost(message, optional, tag = "3")]
    pub cache_write_12h: Option<MeteredRateSnapshot>,
}

/// Meter, unit, and currency use their catalog names.
#[derive(Clone, PartialEq, prost::Message)]
pub struct RateSnapshot {
    #[prost(string, tag = "1")]
    pub meter: String,
    /// Absent if the rate is unknown.
    #[prost(message, optional, tag = "2")]
    pub metered: Option<MeteredRateSnapshot>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct MeteredRateSnapshot {
    #[prost(string, tag = "1")]
    pub amount: String,
    #[prost(string, tag = "2")]
    pub per_quantity: String,
    #[prost(string, tag = "3")]
    pub unit: String,
    #[prost(string, tag = "4")]
    pub currency: String,
    #[prost(bool, tag = "5")]
    pub estimate: bool,
}

impl From<&TokenPrice> for PriceSnapshot {
    fn from(price: &TokenPrice) -> Self {
        let metered = |rate: &Rate| match rate {
            Rate::Unknown(_) => None,
            Rate::Metered(rate) => Some(rate.into()),
        };
        let rates = match &price.base {
            Price::Unknown(_) => Vec::new(),
            Price::Rates(rates) => rates
                .iter()
                .map(|(meter, rate)| RateSnapshot {
                    meter: meter.as_str().to_owned(),
                    metered: metered(rate),
                })
                .collect(),
        };
        Self {
            rates,
            cache_write_1h: price.cache_write_1h.as_ref().and_then(metered),
            cache_write_12h: price.cache_write_12h.as_ref().and_then(metered),
        }
    }
}

impl From<&MeteredRate> for MeteredRateSnapshot {
    fn from(rate: &MeteredRate) -> Self {
        Self {
            amount: rate.amount.to_string(),
            per_quantity: rate.per.quantity.to_string(),
            unit: rate.per.unit.as_str().to_owned(),
            currency: rate.currency.as_str().to_owned(),
            estimate: rate.estimate,
        }
    }
}

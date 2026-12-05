use serde::{Deserialize, Serialize};

use super::Meter;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogRule<T> {
    pub name: String,
    pub condition: String,
    pub priority: i32,
    pub changes: T,
    pub price_book_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_price_rates: Vec<Meter>,
}

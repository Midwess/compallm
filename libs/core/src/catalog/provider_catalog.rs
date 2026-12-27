use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::configuration::{Authentication, Connection, Headers};
use super::{CatalogRule, ConnectionParameter, Protocol, ProviderPatch};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProviderCatalog {
    pub revision_id: u64,
    pub id: String,
    pub research_id: String,
    pub name: String,
    pub description: Option<String>,
    pub logo_url: Option<String>,
    pub connection: Connection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_protocol: Option<Protocol>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub connection_parameters: std::collections::BTreeMap<String, ConnectionParameter>,
    pub config_url: Option<String>,
    pub authentication_options: Vec<Authentication>,
    pub headers: Headers,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<CatalogRule<ProviderPatch>>,
}

impl ProviderCatalog {
    pub fn custom(name: String, connection: Connection) -> Self {
        Self {
            revision_id: 0,
            id: String::new(),
            research_id: String::new(),
            name,
            description: None,
            logo_url: None,
            connection,
            connection_protocol: None,
            connection_parameters: Default::default(),
            config_url: None,
            authentication_options: Vec::new(),
            headers: Headers::new(),
            rules: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogSearch {
    pub terms: Vec<String>,
}

impl FromStr for CatalogSearch {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.chars().count() > 256 || value.split_whitespace().count() > 8 {
            return Err("Search supports up to 256 characters and 8 terms.");
        }
        let mut terms = value
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        terms.sort_unstable();
        terms.dedup();
        Ok(Self { terms })
    }
}

impl TryFrom<&str> for CatalogSearch {
    type Error = <Self as FromStr>::Err;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

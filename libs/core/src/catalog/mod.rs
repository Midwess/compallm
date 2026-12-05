macro_rules! catalog_enum {
    ($name:ident { $($(#[$attr:meta])* $variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
        pub enum $name {
            $($(#[$attr])* #[serde(rename = $value)] $variant),+
        }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $value),+
                }
            }
        }
    };
}

use std::collections::BTreeMap;

mod capability;
mod capability_pricing;
pub mod configuration;
pub(crate) mod configuration_validation;
mod model;
mod model_catalog;
mod parameter;
mod price;
mod provider;
mod provider_catalog;
mod proxy;
mod rule;
pub mod yaml;
pub use model::*;
pub use model_catalog::ModelCatalog;
pub use parameter::*;
pub use price::*;
pub use provider::*;
pub use provider_catalog::{CatalogSearch, ProviderCatalog};
pub use proxy::*;
pub use rule::CatalogRule;
pub use yaml::{
    ActiveRule, Capability, DefaultFields, DefaultSource, FalseOnly, Identity, Metadata, Operation,
    ProviderSource, Reference, Resource, Rule, Section, SourceReference, set_fields,
};

#[derive(Default)]
pub struct Catalog {
    providers: BTreeMap<Reference, Resource<ProviderPatch>>,
    models: BTreeMap<Reference, Resource<ModelPatch>>,
    proxies: BTreeMap<Reference, Resource<ProxyPatch>>,
}

impl Catalog {
    pub const fn providers(&self) -> &BTreeMap<Reference, Resource<ProviderPatch>> {
        &self.providers
    }

    pub const fn models(&self) -> &BTreeMap<Reference, Resource<ModelPatch>> {
        &self.models
    }

    pub const fn proxies(&self) -> &BTreeMap<Reference, Resource<ProxyPatch>> {
        &self.proxies
    }
}

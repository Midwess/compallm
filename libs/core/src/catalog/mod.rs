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

mod model;
mod parameter;
mod price;
mod provider;
mod proxy;
mod resolve;
mod yaml;
pub use model::*;
pub use parameter::*;
pub use price::*;
pub use provider::*;
pub use proxy::*;
pub use resolve::{Catalog, set_fields};
pub use yaml::*;

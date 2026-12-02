mod capture;
pub mod component;
mod container;
#[cfg(feature = "copy-profile")]
#[doc(hidden)]
pub mod copy_profile;
mod decoder;
mod encoder;
mod error;
mod grammar;
mod state;
mod token;
mod value;
mod view;

pub use component::JsonToken;
use component::StringReference;
pub use container::JsonContainer;
pub use decoder::JsonDecoder;
pub use encoder::{JsonEncodeError, JsonEncoder};
pub use error::JsonDecodeError;
pub use value::{JsonArgument, JsonValue};
pub(crate) use view::TextOrArray;
pub use view::{ArrayItems, JsonView, ObjectMembers};

pub(super) struct JsonObjectView<'a>(pub JsonView<&'a str>);
pub(super) struct JsonArrayView<'a>(pub JsonView<&'a str>);

impl<'de: 'a, 'a> serde::Deserialize<'de> for JsonArrayView<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        JsonView::deserialize_array(deserializer).map(Self)
    }
}

impl<'de: 'a, 'a> serde::Deserialize<'de> for JsonObjectView<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_newtype_struct(view::JSON_OBJECT_VIEW, view::ViewVisitor)
            .map(Self)
    }
}

impl JsonContainer {
    pub(super) fn advance_document(&mut self, source: &[u8]) -> Result<(), JsonDecodeError> {
        self.prepare_document(source)
    }
    pub(super) fn deserialize_document<'a, T: serde::Deserialize<'a>>(
        &'a mut self,
        source: &'a [u8],
    ) -> Result<T, JsonDecodeError> {
        self.decode_document(source)
    }
    pub(super) fn restart_document(&mut self) {
        self.reset_document();
    }
}

impl<S> JsonView<S> {
    pub(super) fn retain_validated<T>(self, retain: impl FnOnce(S) -> T) -> JsonView<T> {
        self.retain_source(retain)
    }
}

impl JsonEncoder {
    pub(super) fn restart_document(&mut self) -> Result<(), JsonEncodeError> {
        self.reset_document()
    }
}

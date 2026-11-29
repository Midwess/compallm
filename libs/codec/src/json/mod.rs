mod capture;
pub mod component;
mod container;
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
pub use view::{ArrayItems, JsonView, ObjectMembers};

impl JsonDecoder {
    pub(super) fn advance_document(&mut self, source: &[u8]) -> Result<(), JsonDecodeError> {
        self.prepare_document(source)
    }
}

impl JsonEncoder {
    pub(super) fn restart_document(&mut self) -> Result<(), JsonEncodeError> {
        self.reset_document()
    }
}

mod calls;
mod citation;
mod completed;
mod finish;
mod grounding;
mod header;
pub mod native;
mod output;
mod read;
pub(super) mod sse;
pub(super) mod text;

pub use completed::CompletedResponse;
pub(super) use {
    calls::{Call, CallQueue, object_arguments},
    citation::{Citation, StreamCitations},
    completed::{Choice, Summary},
    finish::Finish,
    header::{Header, unique_id},
    output::{BufferedEncoder, Output},
    read::{Few, reasoning_text},
};

use crate::json::JsonToken;
use std::cell::Cell;

#[derive(Default)]
pub(super) struct DecodeState(Cell<bool>);

impl DecodeState {
    pub(super) fn begin<E>(&self, invalid: E) -> Result<(), E> {
        if self.0.replace(true) {
            Err(invalid)
        } else {
            Ok(())
        }
    }

    pub(super) fn succeeded(&self) {
        self.0.set(false);
    }

    pub(super) fn failed(&self) -> bool {
        self.0.get()
    }

    pub(super) fn finish<E>(&self, complete: bool, invalid: E, incomplete: E) -> Result<(), E> {
        if self.failed() {
            Err(invalid)
        } else if !complete {
            Err(incomplete)
        } else {
            Ok(())
        }
    }
}

impl JsonToken<'_> {
    pub(super) fn skip_nested(depth: &mut usize, token: &JsonToken<'_>) -> bool {
        if *depth == 0 {
            return false;
        }
        match token {
            JsonToken::ObjectStart(_) | JsonToken::ArrayStart(_) => *depth += 1,
            JsonToken::ObjectEnd | JsonToken::ArrayEnd => *depth -= 1,
            _ => {}
        }
        true
    }
}

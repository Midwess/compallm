use crate::llm::text::component::ResponseMetadata;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

/// The response metadata that a stream has reported so far.
#[derive(Default)]
pub(in crate::llm::text) struct Header {
    metadata: ResponseMetadata,
    started: bool,
}

impl Header {
    /// Returns whether the stream can start, because its id and model are known.
    pub(in crate::llm::text) fn read<S: AsRef<str>>(
        &mut self,
        metadata: &ResponseMetadata<S>,
    ) -> bool {
        if !self.started {
            self.metadata.fill(metadata);
        }
        !self.metadata.id.is_empty() && !self.metadata.model.is_empty()
    }

    /// Returns the metadata the first time, with fallbacks for missing values.
    pub(in crate::llm::text) fn start(&mut self, prefix: &str) -> Option<&ResponseMetadata> {
        if std::mem::replace(&mut self.started, true) {
            return None;
        }
        self.metadata.complete(prefix);
        Some(&self.metadata)
    }

    pub(in crate::llm::text) fn metadata(&self) -> &ResponseMetadata {
        &self.metadata
    }
}

impl ResponseMetadata {
    pub(in crate::llm::text) fn as_borrowed(&self) -> ResponseMetadata<&str> {
        ResponseMetadata {
            id: &self.id,
            created: self.created,
            model: &self.model,
            provider: self.provider.as_deref(),
            system_fingerprint: self.system_fingerprint.as_deref(),
            service_tier: self.service_tier.as_deref(),
            incomplete: None,
        }
    }

    /// Takes the values that are still missing from `other`.
    pub(in crate::llm::text) fn fill<S: AsRef<str>>(&mut self, other: &ResponseMetadata<S>) {
        for (held, value) in [(&mut self.id, &other.id), (&mut self.model, &other.model)] {
            if held.is_empty() {
                held.push_str(value.as_ref());
            }
        }
        self.created = self.created.or(other.created);
        for (held, value) in [
            (&mut self.provider, &other.provider),
            (&mut self.system_fingerprint, &other.system_fingerprint),
            (&mut self.service_tier, &other.service_tier),
        ] {
            if let Some(value) = value {
                held.get_or_insert_with(|| value.as_ref().to_owned());
            }
        }
    }

    /// Replaces missing values that clients require.
    pub(in crate::llm::text) fn complete(&mut self, prefix: &str) {
        if self.id.is_empty() {
            self.id = unique_id(prefix);
        }
        if self.model.is_empty() {
            self.model.push_str("unknown");
        }
        self.created
            .get_or_insert_with(ResponseMetadata::response_timestamp);
    }
}

pub(in crate::llm::text) fn unique_id(prefix: &str) -> String {
    let random = || RandomState::new().build_hasher().finish();
    format!("{prefix}{:016x}{:016x}", random(), random())
}

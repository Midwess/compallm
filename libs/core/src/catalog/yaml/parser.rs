use std::borrow::Cow;

use anyhow::{Context, Result};

use crate::catalog::Catalog;

use super::document::Document;

impl Catalog {
    /// Deserialize a YAML stream and validate the resolved definitions.
    pub fn from_yaml(yaml: &str) -> Result<Self> {
        Self::resolve(parse_documents(yaml)?)
    }

    /// Load the public seed, resolving references across input files.
    pub fn from_public_sources<'a>(
        sources: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self> {
        let mut documents = Vec::new();
        for (name, yaml) in sources {
            documents.extend(parse_documents(yaml).with_context(|| format!("reading {name}"))?);
        }
        let catalog = Self::resolve(documents)?;
        super::validations::validate_public_catalog(&catalog)?;
        Ok(catalog)
    }

    /// Export the authored definitions, including their pinned bases and rule removals.
    pub fn to_yaml(&self) -> Result<String> {
        let documents = self
            .providers()
            .values()
            .map(|entry| Document::Provider(Cow::Borrowed(entry.authored())))
            .chain(
                self.models()
                    .values()
                    .map(|entry| Document::Model(Cow::Borrowed(entry.authored()))),
            )
            .chain(
                self.proxies()
                    .values()
                    .map(|entry| Document::Proxy(Cow::Borrowed(entry.authored()))),
            );
        let mut yaml = String::new();
        for (index, document) in documents.enumerate() {
            if index != 0 {
                yaml.push_str("---\n");
            }
            serde_saphyr::to_fmt_writer(&mut yaml, &document)
                .context("cannot serialize catalog YAML")?;
        }
        Ok(yaml)
    }
}

fn parse_documents(yaml: &str) -> Result<Vec<Document<'static>>> {
    let options = serde_saphyr::options! {
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        budget: serde_saphyr::budget! {
            max_documents: 16_384,
            max_nodes: 4_000_000,
            max_events: 10_000_000,
        },
    };
    serde_saphyr::from_str_multiple_with_options(yaml, options).context("invalid catalog YAML")
}

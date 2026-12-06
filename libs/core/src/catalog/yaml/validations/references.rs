use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result, ensure};

use crate::catalog::{Catalog, Reference, Resource, SourceReference};

pub(in crate::catalog::yaml) fn validate_references(catalog: &Catalog) -> Result<()> {
    for model in catalog.models().values() {
        ensure!(model.set.provider.is_some(), "model has no provider");
        for provider in model.patches().filter_map(|patch| patch.provider.as_ref()) {
            ensure!(
                catalog.providers().contains_key(provider),
                "unknown provider {provider}"
            );
        }
        ensure!(
            model
                .set
                .model
                .as_deref()
                .is_some_and(|model| !model.trim().is_empty()),
            "model {} has no upstream identifier",
            model.metadata.reference()
        );
    }
    for (reference, provider) in catalog.providers() {
        for models in provider.patches().filter_map(|patch| patch.models.as_ref()) {
            for model in models.values() {
                let model = catalog
                    .models()
                    .get(model)
                    .with_context(|| format!("unknown model {model}"))?;
                let model_provider = &catalog.providers()[model
                    .set
                    .provider
                    .as_ref()
                    .context("model has no provider")?];
                let compatible_provider = model_provider.metadata.id() == provider.metadata.id()
                    || std::iter::successors(Some(reference), |ancestor| {
                        catalog.providers()[*ancestor].authored().base.as_ref()
                    })
                    .any(|ancestor| model.set.provider.as_ref() == Some(ancestor));
                ensure!(
                    compatible_provider,
                    "model {} belongs to another provider",
                    model.metadata.reference()
                );
            }
        }
    }
    for proxy in catalog.proxies().values() {
        let targets = proxy.patches().filter_map(|patch| patch.targets.as_ref());
        for target in targets.flat_map(|targets| targets.values()) {
            ensure!(
                catalog.models().contains_key(&target.model),
                "unknown target {}",
                target.model
            );
        }
    }
    Ok(())
}

pub(in crate::catalog::yaml) fn validate_identities<P>(
    resources: &BTreeMap<Reference, Resource<P>>,
) -> Result<()> {
    let mut identities = HashMap::with_capacity(resources.len());
    let mut names = HashMap::with_capacity(resources.len());
    for resource in resources.values() {
        let metadata = &resource.metadata;
        let name = (metadata.namespace(), metadata.name());
        ensure!(
            *identities.entry(metadata.id()).or_insert(name) == name
                && *names.entry(name).or_insert(metadata.id()) == metadata.id(),
            "inconsistent resource identity for {}",
            metadata.reference()
        );
    }

    Ok(())
}

pub(in crate::catalog::yaml) fn check_default_sources<P>(
    resources: &BTreeMap<Reference, Resource<P>>,
) -> Result<()> {
    fn dependencies<P>(resource: &Resource<P>) -> impl Iterator<Item = &Reference> {
        resource
            .fallback
            .values()
            .flatten()
            .filter_map(|source| match &source.source {
                SourceReference::Definition(reference) => Some(reference),
                SourceReference::Provider(_) => None,
            })
    }

    let mut checked = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    let mut pending = Vec::new();
    for (reference, resource) in resources {
        if checked.contains(reference) || resource.fallback.is_empty() {
            continue;
        }
        visiting.insert(reference);
        pending.push((reference, dependencies(resource)));
        while let Some((reference, children)) = pending.last_mut() {
            if let Some(child) = children.next() {
                if checked.contains(child) {
                    continue;
                }
                ensure!(
                    visiting.insert(child),
                    "cycle in catalog defaults at {child}"
                );
                let resource = resources
                    .get(child)
                    .with_context(|| format!("unknown default source {child}"))?;
                pending.push((child, dependencies(resource)));
            } else {
                visiting.remove(*reference);
                checked.insert(*reference);
                pending.pop();
            }
        }
    }
    Ok(())
}

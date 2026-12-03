use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{
    Document, ModelPatch, ProviderPatch, ProxyPatch, Reference, Resource, Rule, Section,
    SourceReference,
    yaml::{validate_metadata, validate_model, validate_provider, validate_proxy},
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

impl TryFrom<Vec<Document>> for Catalog {
    type Error = anyhow::Error;

    fn try_from(documents: Vec<Document>) -> Result<Self> {
        let mut catalog = Self::default();
        let mut provider_origins = BTreeMap::new();
        for document in documents {
            match document {
                Document::Provider(resource) => {
                    if let Some(base) = &resource.base {
                        provider_origins.insert(resource.metadata.reference(), base.clone());
                    }
                    insert(&mut catalog.providers, resource)?;
                }
                Document::Model(resource) => insert(&mut catalog.models, resource)?,
                Document::Proxy(resource) => insert(&mut catalog.proxies, resource)?,
            }
        }
        catalog.providers = resolve(catalog.providers)?;
        catalog.models = resolve(catalog.models)?;
        catalog.proxies = resolve(catalog.proxies)?;

        for model in catalog.models.values() {
            let provider = model
                .set
                .provider
                .as_ref()
                .context("model has no provider")?;
            ensure!(
                catalog.providers.contains_key(provider),
                "unknown provider {provider}"
            );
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
        for (reference, provider) in &catalog.providers {
            if let Some(models) = &provider.set.models {
                for model in models.values() {
                    let model = catalog
                        .models
                        .get(model)
                        .with_context(|| format!("unknown model {model}"))?;
                    let model_provider = &catalog.providers[model
                        .set
                        .provider
                        .as_ref()
                        .context("model has no provider")?];
                    let compatible_provider = model_provider.metadata.id()
                        == provider.metadata.id()
                        || std::iter::successors(Some(reference), |ancestor| {
                            provider_origins.get(*ancestor)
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
        for proxy in catalog.proxies.values() {
            let targets = proxy
                .set
                .targets
                .iter()
                .chain(proxy.rules.values().filter_map(|rule| match rule {
                    Rule::Active(rule) => rule.set.targets.as_ref(),
                    Rule::Remove(_) => None,
                }));
            for target in targets.flat_map(|targets| targets.values()) {
                ensure!(
                    catalog.models.contains_key(&target.model),
                    "unknown target {}",
                    target.model
                );
            }
        }
        let mut conditions = HashSet::new();
        for resource in catalog.providers.values() {
            validate_provider(resource, &mut conditions)
                .with_context(|| format!("invalid provider {}", resource.metadata.reference()))?;
        }
        for resource in catalog.models.values() {
            validate_model(resource, &mut conditions)
                .with_context(|| format!("invalid model {}", resource.metadata.reference()))?;
        }
        for resource in catalog.proxies.values() {
            validate_proxy(resource, &mut conditions)
                .with_context(|| format!("invalid proxy {}", resource.metadata.reference()))?;
        }
        Ok(catalog)
    }
}

fn insert<P>(
    resources: &mut BTreeMap<Reference, Resource<P>>,
    resource: Resource<P>,
) -> Result<()> {
    validate_metadata(&resource.metadata)?;
    let reference = resource.metadata.reference();
    ensure!(
        resources.insert(reference.clone(), resource).is_none(),
        "duplicate resource {reference}"
    );
    Ok(())
}

fn resolve<P>(
    resources: BTreeMap<Reference, Resource<P>>,
) -> Result<BTreeMap<Reference, Resource<P>>>
where
    P: Clone + Serialize + DeserializeOwned,
{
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

    let mut visiting = BTreeSet::new();
    let resolved = if resources.values().all(|resource| resource.base.is_none()) {
        let mut resources = resources;
        for resource in resources.values_mut() {
            resource
                .rules
                .retain(|_, rule| matches!(rule, Rule::Active(_)));
        }
        resources
    } else {
        let mut resolved = BTreeMap::new();
        for reference in resources.keys() {
            inherit(reference, &resources, &mut resolved, &mut visiting)?;
        }
        resolved
    };
    let mut checked = BTreeSet::new();
    for reference in resolved.keys() {
        check_default_sources(reference, &resolved, &mut checked, &mut visiting)?;
    }
    Ok(resolved)
}

fn inherit<P>(
    reference: &Reference,
    resources: &BTreeMap<Reference, Resource<P>>,
    resolved: &mut BTreeMap<Reference, Resource<P>>,
    visiting: &mut BTreeSet<Reference>,
) -> Result<()>
where
    P: Clone + Serialize + DeserializeOwned,
{
    if resolved.contains_key(reference) {
        return Ok(());
    }
    ensure!(
        visiting.insert(reference.clone()),
        "cycle in catalog inheritance at {reference}"
    );
    let mut resource = resources
        .get(reference)
        .with_context(|| format!("unknown resource {reference}"))?
        .clone();
    if let Some(base) = resource.base.take() {
        inherit(&base, resources, resolved, visiting)?;
        let price_fallback = resource.fallback.get(&Section::Price).is_some_and(|sources| {
            sources.iter().any(|source| {
                matches!(&source.source, SourceReference::Definition(reference) if reference == &base)
            })
        });
        let base = &resolved[&base];
        let local = serde_json::to_value(&resource.set)?;
        let mut effective = serde_json::to_value(&base.set)?;
        if price_fallback && let Value::Object(fields) = &mut effective {
            fields.remove("price");
            fields.remove("schedule");
            fields.remove("creditConversion");
        }
        merge(&mut effective, local.clone(), &[]);
        resource.set = serde_json::from_value(effective)?;

        let mut inherited_rules = base.rules.clone();
        for rule in resource.rules.keys() {
            inherited_rules.remove(rule);
        }
        let mut rules = BTreeMap::new();
        for (name, rule) in inherited_rules {
            if let Rule::Active(mut rule) = rule {
                let mut inherited = serde_json::to_value(&rule.set)?;
                if price_fallback && let Value::Object(fields) = &mut inherited {
                    fields.remove("price");
                }
                subtract(&mut inherited, &local, &[]);
                if inherited
                    .as_object()
                    .is_some_and(|fields| !fields.is_empty())
                {
                    rule.set = serde_json::from_value(inherited)?;
                    rules.insert(name, Rule::Active(rule));
                }
            }
        }
        let mut local_rules = resource.rules;
        local_rules.retain(|_, rule| matches!(rule, Rule::Active(_)));
        if !rules.is_empty() && !local_rules.is_empty() {
            let next = normalize_ranks(&mut rules, 0)?;
            normalize_ranks(&mut local_rules, next)?;
        }
        rules.extend(local_rules);
        resource.rules = rules;
        let mut sources = base.fallback.clone();
        sources.extend(resource.fallback);
        resource.fallback = sources;
    } else {
        resource
            .rules
            .retain(|_, rule| matches!(rule, Rule::Active(_)));
    }
    visiting.remove(reference);
    resolved.insert(reference.clone(), resource);
    Ok(())
}

fn normalize_ranks<P>(rules: &mut BTreeMap<String, Rule<P>>, first: i32) -> Result<i32> {
    let priorities = rules
        .values()
        .filter_map(|rule| match rule {
            Rule::Active(rule) => Some(rule.priority),
            Rule::Remove(_) => None,
        })
        .collect::<BTreeSet<_>>();
    let count = i32::try_from(priorities.len())?;
    let next = first
        .checked_add(count)
        .context("too many rule priorities")?;
    let normalized = priorities
        .into_iter()
        .zip(first..next)
        .collect::<HashMap<_, _>>();
    for rule in rules.values_mut() {
        if let Rule::Active(rule) = rule {
            rule.priority = normalized[&rule.priority];
        }
    }
    Ok(next)
}

fn atomic<'a>(mut path: impl Iterator<Item = &'a str>) -> bool {
    match (path.next(), path.next(), path.next()) {
        (Some("models" | "targets"), None, None)
        | (Some("price"), Some(_), None)
        | (Some("authentication"), Some("credentialRef"), None) => true,
        (Some("request"), Some("parameters"), Some(_)) => {
            path.next().is_some() && path.next().is_none()
        }
        _ => false,
    }
}

fn merge(base: &mut Value, local: Value, path: &[&str]) {
    if !atomic(path.iter().copied())
        && base.is_object()
        && local.is_object()
        && let (Some(base), Value::Object(local)) = (base.as_object_mut(), &local)
    {
        for (key, value) in local {
            let mut child = path.to_vec();
            child.push(key);
            merge(
                base.entry(key).or_insert(Value::Null),
                value.clone(),
                &child,
            );
        }
    } else {
        *base = local;
    }
}

fn subtract(inherited: &mut Value, local: &Value, path: &[&str]) -> bool {
    if atomic(path.iter().copied()) {
        return true;
    }
    if let (Some(inherited), Some(local)) = (inherited.as_object_mut(), local.as_object()) {
        inherited.retain(|key, value| {
            let mut child = path.to_vec();
            child.push(key);
            local
                .get(key)
                .is_none_or(|local| !subtract(value, local, &child))
        });
        return inherited.is_empty();
    }
    true
}

fn check_default_sources<P>(
    reference: &Reference,
    resources: &BTreeMap<Reference, Resource<P>>,
    checked: &mut BTreeSet<Reference>,
    visiting: &mut BTreeSet<Reference>,
) -> Result<()> {
    if checked.contains(reference) {
        return Ok(());
    }
    ensure!(
        visiting.insert(reference.clone()),
        "cycle in catalog defaults at {reference}"
    );
    let resource = resources
        .get(reference)
        .with_context(|| format!("unknown default source {reference}"))?;
    for sources in resource.fallback.values() {
        for source in sources {
            if let SourceReference::Definition(reference) = &source.source {
                check_default_sources(reference, resources, checked, visiting)?;
            }
        }
    }
    visiting.remove(reference);
    checked.insert(reference.clone());
    Ok(())
}

pub fn set_fields<P: Serialize>(patch: &P) -> serde_json::Result<Vec<String>> {
    fn collect(fields: &mut Vec<String>, path: String, value: &Value) {
        if !path.is_empty() {
            if atomic(path.split('.')) {
                fields.push(path);
                return;
            }
            fields.push(path.clone());
        }
        if let Value::Object(object) = value {
            for (key, value) in object {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                collect(fields, child, value);
            }
        }
    }

    let mut fields = Vec::new();
    collect(&mut fields, String::new(), &serde_json::to_value(patch)?);
    Ok(fields)
}

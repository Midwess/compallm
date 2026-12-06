use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{
    document::Document,
    validations::{check_default_sources, validate, validate_identities},
};
use crate::catalog::{ActiveRule, Catalog, Reference, Resource, Rule, Section, SourceReference};

impl Catalog {
    pub(super) fn resolve(documents: Vec<Document<'static>>) -> Result<Self> {
        let mut catalog = Self::default();
        for document in documents {
            match document {
                Document::Provider(resource) => {
                    insert(&mut catalog.providers, resource.into_owned())?
                }
                Document::Model(resource) => insert(&mut catalog.models, resource.into_owned())?,
                Document::Proxy(resource) => insert(&mut catalog.proxies, resource.into_owned())?,
            }
        }
        catalog.providers = resolve(catalog.providers)?;
        catalog.models = resolve(catalog.models)?;
        catalog.proxies = resolve(catalog.proxies)?;

        validate(&catalog)?;
        Ok(catalog)
    }
}

fn insert<P: Clone>(
    resources: &mut BTreeMap<Reference, Resource<P>>,
    mut resource: Resource<P>,
) -> Result<()> {
    resource.preserve_authored();
    let reference = resource.metadata.reference();
    ensure!(
        resources.insert(reference.clone(), resource).is_none(),
        "duplicate resource {reference}"
    );
    Ok(())
}

fn resolve<P>(
    mut resources: BTreeMap<Reference, Resource<P>>,
) -> Result<BTreeMap<Reference, Resource<P>>>
where
    P: Clone + Serialize + DeserializeOwned,
{
    validate_identities(&resources)?;

    let resolved = if resources.values().all(|resource| resource.base.is_none()) {
        for resource in resources.values_mut() {
            resource
                .rules
                .retain(|_, rule| matches!(rule, Rule::Active(_)));
        }
        resources
    } else {
        let mut resolved = BTreeMap::new();
        let mut pending = Vec::new();
        while let Some(mut reference) = resources.keys().next().cloned() {
            while !resolved.contains_key(&reference) {
                let Some(resource) = resources.remove(&reference) else {
                    if pending.iter().any(|(key, _)| key == &reference) {
                        anyhow::bail!("cycle in catalog inheritance at {reference}");
                    }
                    anyhow::bail!("unknown resource {reference}");
                };
                let base = resource.base.clone();
                pending.push((reference, resource));
                let Some(base) = base else { break };
                reference = base;
            }
            while let Some((reference, mut resource)) = pending.pop() {
                if let Some(base) = resource.base.take() {
                    inherit(&mut resource, &base, &resolved[&base])?;
                } else {
                    resource
                        .rules
                        .retain(|_, rule| matches!(rule, Rule::Active(_)));
                }
                resolved.insert(reference, resource);
            }
        }
        resolved
    };
    check_default_sources(&resolved)?;
    Ok(resolved)
}

fn inherit<P>(
    resource: &mut Resource<P>,
    base_reference: &Reference,
    base: &Resource<P>,
) -> Result<()>
where
    P: Serialize + DeserializeOwned,
{
    let price_fallback = resource.fallback.get(&Section::Price).is_some_and(|sources| {
            sources.iter().any(|source| {
                matches!(&source.source, SourceReference::Definition(reference) if reference == base_reference)
            })
        });
    let local = serde_json::to_value(&resource.set)?;
    let local_price = local.get("price");
    let mut effective = serde_json::to_value(&base.set)?;
    if price_fallback && let Value::Object(fields) = &mut effective {
        fields.remove("price");
        fields.remove("schedule");
    }
    merge(&mut effective, &local, &[]);
    resource.set = serde_json::from_value(effective)?;

    let mut rules = BTreeMap::new();
    for (name, rule) in &base.rules {
        if resource.rules.contains_key(name) {
            continue;
        }
        let Rule::Active(rule) = rule else { continue };
        let mut inherited = serde_json::to_value(&rule.set)?;
        if price_fallback && let Value::Object(fields) = &mut inherited {
            fields.remove("price");
        }
        let remove_price_rates: Vec<_> = rule
            .remove_price_rates
            .iter()
            .copied()
            .filter(|meter| {
                !price_fallback
                    && local_price.is_none_or(|price| {
                        price.is_object() && price.get(meter.as_str()).is_none()
                    })
            })
            .collect();
        subtract(&mut inherited, &local, &[]);
        if !remove_price_rates.is_empty()
            || inherited
                .as_object()
                .is_some_and(|fields| !fields.is_empty())
        {
            rules.insert(
                name.clone(),
                Rule::Active(ActiveRule {
                    when: rule.when.clone(),
                    priority: rule.priority,
                    remove_price_rates,
                    set: serde_json::from_value(inherited)?,
                }),
            );
        }
    }
    let mut local_rules = std::mem::take(&mut resource.rules);
    local_rules.retain(|_, rule| matches!(rule, Rule::Active(_)));
    if !rules.is_empty() && !local_rules.is_empty() {
        let next = normalize_ranks(&mut rules, 0)?;
        normalize_ranks(&mut local_rules, next)?;
    }
    rules.extend(local_rules);
    resource.rules = rules;
    let mut sources = base.fallback.clone();
    sources.append(&mut resource.fallback);
    resource.fallback = sources;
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

fn merge(base: &mut Value, local: &Value, path: &[&str]) {
    if !atomic(path.iter().copied())
        && let (Some(base), Some(local)) = (base.as_object_mut(), local.as_object())
    {
        for (key, value) in local {
            let mut child = path.to_vec();
            child.push(key);
            merge(base.entry(key).or_insert(Value::Null), value, &child);
        }
    } else {
        base.clone_from(local);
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

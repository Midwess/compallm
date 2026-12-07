use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result, ensure};

use crate::catalog::{
    AuthenticationKind, Catalog, ConfigUrl, Meter, ModelPatch, Price, ProviderPatch, ProxyPatch,
};

use super::{ActiveRule, Resource, Rule, Section, SourceReference};

mod references;
mod values;

pub(super) use references::{check_default_sources, validate_identities};

pub(super) fn validate(catalog: &Catalog) -> Result<()> {
    references::validate_references(catalog)?;
    let mut conditions = HashSet::new();
    for (reference, resource) in catalog.providers() {
        validate_provider(resource, &mut conditions)
            .with_context(|| format!("invalid provider {reference}"))?;
    }
    for (reference, resource) in catalog.models() {
        validate_model(resource, &mut conditions)
            .with_context(|| format!("invalid model {reference}"))?;
    }
    for (reference, resource) in catalog.proxies() {
        validate_proxy(resource, &mut conditions)
            .with_context(|| format!("invalid proxy {reference}"))?;
    }
    Ok(())
}

pub(super) fn resource_key(text: &str) -> bool {
    text.as_bytes().split_first().is_some_and(|(&first, rest)| {
        (first.is_ascii_lowercase() || first.is_ascii_digit())
            && rest
                .iter()
                .all(|&ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
    })
}

fn validate_provider<'a>(
    resource: &'a Resource<ProviderPatch>,
    conditions: &mut HashSet<&'a str>,
) -> Result<()> {
    validate_provider_patch(&resource.set)?;
    validate_rules(
        resource,
        conditions,
        &[
            Section::Authentication,
            Section::Connection,
            Section::Headers,
            Section::Models,
        ],
        |rule| {
            ensure!(
                rule.remove_price_rates.is_empty(),
                "provider rules cannot remove price rates"
            );
            ensure!(
                rule.set.logo_url.is_none(),
                "provider logos cannot vary by rule"
            );
            validate_provider_patch(&rule.set)
        },
    )
}

fn validate_provider_patch(patch: &ProviderPatch) -> Result<()> {
    if let Some(logo) = &patch.logo_url {
        ensure!(
            !logo.chars().any(|ch| ch.is_whitespace() || ch.is_control()),
            "provider logo URL cannot contain whitespace or control characters"
        );
        if let Some(path) = logo.strip_prefix('/') {
            ensure!(
                !path.is_empty() && !path.starts_with('/') && !path.contains('\\'),
                "expected a same-origin provider logo path"
            );
        } else {
            let url = url::Url::parse(logo).context("invalid provider logo URL")?;
            let absolute = logo.split_once("://").is_some_and(|(scheme, authority)| {
                scheme.eq_ignore_ascii_case(url.scheme()) && !authority.starts_with(['/', '\\'])
            });
            ensure!(
                absolute
                    && matches!(url.scheme(), "http" | "https")
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none(),
                "expected an HTTP provider logo URL without credentials"
            );
        }
    }
    if let Some(url) = patch.config_url.as_ref().and_then(ConfigUrl::url) {
        validate_provider_url(url).context("invalid provider discovery URL")?;
    }
    if let Some(connection) = &patch.connection {
        if let Some(url) = &connection.base_url {
            validate_provider_url(url).context("invalid provider base URL")?;
        }
        ensure!(connection.timeout_ms != Some(0), "zero provider timeout");
    }
    if let Some(authentication) = &patch.authentication
        && authentication.kind == Some(AuthenticationKind::Adapter)
    {
        ensure!(
            authentication
                .name
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty()),
            "custom authentication requires a named adapter"
        );
    }
    Ok(())
}

/// The bundled public catalog has no organization installations or credential bindings.
pub(super) fn validate_public_catalog(catalog: &Catalog) -> Result<()> {
    ensure!(
        catalog.proxies().is_empty(),
        "the public catalog cannot install a proxy"
    );
    for (reference, provider) in catalog.providers() {
        for patch in provider.patches() {
            ensure!(
                patch
                    .authentication
                    .as_ref()
                    .is_none_or(|auth| auth.credential_ref.is_none()),
                "public provider {reference} must not bind a credential"
            );
        }
    }
    Ok(())
}

fn validate_provider_url(value: &str) -> Result<()> {
    let url = url::Url::parse(value)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "expected an HTTP URL without credentials, query or fragment"
    );
    Ok(())
}

fn validate_model<'a>(
    resource: &'a Resource<ModelPatch>,
    conditions: &mut HashSet<&'a str>,
) -> Result<()> {
    validate_model_patch(&resource.set)?;
    validate_rules(
        resource,
        conditions,
        &[
            Section::Capabilities,
            Section::Limits,
            Section::Model,
            Section::Operations,
            Section::Price,
            Section::Provider,
            Section::ReportedCost,
            Section::Request,
            Section::Schedule,
        ],
        |rule| {
            validate_price_removals(&rule.remove_price_rates, rule.set.price.as_ref())?;
            validate_model_patch(&rule.set)
        },
    )
}

fn validate_model_patch(patch: &ModelPatch) -> Result<()> {
    if let Some(capabilities) = &patch.capabilities {
        for (&capability, configuration) in capabilities {
            values::validate_capability(capability, configuration)?;
        }
    }
    if let Some(price) = &patch.price {
        values::validate_price(price)?;
    }
    if let Some(operations) = &patch.operations {
        ensure!(
            operations.iter().collect::<BTreeSet<_>>().len() == operations.len(),
            "duplicate model operation"
        );
    }
    if let Some(limits) = &patch.limits {
        values::validate_limits(limits)?;
    }
    if let Some(parameters) = patch
        .request
        .as_ref()
        .and_then(|request| request.parameters.as_ref())
    {
        for (operation, parameters) in parameters {
            ensure!(
                patch
                    .operations
                    .as_ref()
                    .is_none_or(|operations| operations.contains(operation)),
                "request parameters for undeclared operation {}",
                operation.as_str()
            );
            values::validate_parameters(parameters)?;
        }
    }
    if let Some(schedules) = &patch.schedule {
        for (name, schedule) in schedules {
            ensure!(
                !name.trim().is_empty() && !schedule.timezone.trim().is_empty(),
                "invalid schedule name or timezone"
            );
            ensure!(
                !schedule.weekdays.is_empty()
                    && schedule.weekdays.iter().all(|day| (1..=7).contains(day))
                    && schedule.weekdays.iter().collect::<BTreeSet<_>>().len()
                        == schedule.weekdays.len(),
                "invalid schedule weekdays"
            );
            validate_time(&schedule.start, false)?;
            validate_time(&schedule.end, true)?;
        }
    }
    Ok(())
}

fn validate_time(text: &str, is_end: bool) -> Result<()> {
    if is_end && text == "24:00" {
        return Ok(());
    }
    let (hour, minute) = text.split_once(':').context("expected HH:MM")?;
    ensure!(
        hour.len() == 2
            && minute.len() == 2
            && hour
                .bytes()
                .chain(minute.bytes())
                .all(|byte| byte.is_ascii_digit())
            && hour.parse::<u8>().is_ok_and(|hour| hour < 24)
            && minute.parse::<u8>().is_ok_and(|minute| minute < 60),
        "invalid schedule time"
    );
    Ok(())
}

fn validate_proxy<'a>(
    resource: &'a Resource<ProxyPatch>,
    conditions: &mut HashSet<&'a str>,
) -> Result<()> {
    validate_proxy_patch(&resource.set)?;
    validate_rules(
        resource,
        conditions,
        &[
            Section::CostPolicy,
            Section::Match,
            Section::Price,
            Section::Retry,
            Section::Selection,
            Section::Targets,
        ],
        |rule| {
            validate_price_removals(&rule.remove_price_rates, rule.set.price.as_ref())?;
            validate_proxy_patch(&rule.set)
        },
    )
}

fn validate_proxy_patch(patch: &ProxyPatch) -> Result<()> {
    ensure!(
        patch
            .targets
            .as_ref()
            .is_none_or(|targets| !targets.is_empty()),
        "proxy targets must not be empty"
    );
    if let Some(price) = &patch.price {
        values::validate_price(price)?;
    }
    Ok(())
}

fn validate_price_removals(meters: &[Meter], price: Option<&Price>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for &meter in meters {
        ensure!(seen.insert(meter), "duplicate price rate removal");
        ensure!(
            !matches!(price, Some(Price::Rates(rates)) if rates.contains_key(&meter)),
            "cannot set and remove the same price rate: {}",
            meter.as_str()
        );
    }
    Ok(())
}

fn validate_rules<'a, T>(
    resource: &'a Resource<T>,
    conditions: &mut HashSet<&'a str>,
    allowed_sections: &[Section],
    validate: impl Fn(&ActiveRule<T>) -> Result<()>,
) -> Result<()> {
    for (name, rule) in &resource.rules {
        ensure!(!name.trim().is_empty(), "empty rule name");
        if let Rule::Active(rule) = rule {
            if conditions.insert(&rule.when) {
                cel::parser::Parser::default()
                    .parse(&rule.when)
                    .map_err(|error| anyhow::anyhow!("{error}"))
                    .with_context(|| format!("invalid condition for rule {name}"))?;
            }
            validate(rule).with_context(|| format!("invalid changes in rule {name}"))?;
        }
    }
    for (section, sources) in &resource.fallback {
        ensure!(
            allowed_sections.contains(section),
            "invalid default source section {}",
            section.as_str()
        );
        for source in sources {
            match source.source {
                SourceReference::Provider(_) => ensure!(
                    source
                        .adapter
                        .as_deref()
                        .is_some_and(|name| !name.trim().is_empty())
                        && source.max_age_seconds.is_some_and(|seconds| seconds > 0),
                    "provider metadata requires a named adapter and a positive maximum age"
                ),
                SourceReference::Definition(_) => ensure!(
                    source.adapter.is_none() && source.max_age_seconds.is_none(),
                    "catalog defaults do not take a metadata adapter or maximum age"
                ),
            }
        }
    }
    Ok(())
}

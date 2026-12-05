use compallm_core::catalog::{Catalog, Meter, Price, Rate, Rule};

const PROVIDER: &str = r#"apiVersion: compallm/v1alpha1
kind: Provider
metadata:
  id: '18446744073709551615'
  namespace: test
  name: up
  revision: '1'
set:
  config_url: https://api.example.test/v1/models
"#;

const MODEL: &str = r#"
---
apiVersion: compallm/v1alpha1
kind: Model
metadata:
  id: '10'
  namespace: test
  name: base
  revision: '1'
set:
  model: base
  provider: test/up@1
  price:
    input_tokens:
      amount: '0.25'
      currency: USD
      per:
        quantity: '1000000'
        unit: token
    output_tokens:
      amount: '0.50'
      currency: USD
      per:
        quantity: '1000000'
        unit: token
rules:
  weekend:
    when: request.batch
    priority: 15
    set:
      limits:
        input: 2000
  regional:
    when: response.region == "us"
    priority: 20
    removePriceRates: [output_tokens]
    set: {}
"#;

const CHILD: &str = r#"
---
apiVersion: compallm/v1alpha1
kind: Model
metadata:
  id: '11'
  namespace: test
  name: child
  revision: '1'
use: test/base@1
set:
  limits:
    output: 100
rules:
  weekend: false
  priority:
    when: response.service_tier == "priority"
    priority: -5
    set:
      price:
        input_tokens:
          amount: '1.000000000000000000000001'
          currency: USD
          per:
            quantity: '1000000'
            unit: token
"#;

#[test]
fn retains_provider_pricing_when_its_base_is_a_price_fallback() {
    let fallback = r#"
fallback:
  price:
  - use: test/base@1
    fields: [input_tokens]
    estimate: true
"#;
    let yaml = [PROVIDER, MODEL, CHILD, fallback].concat();
    let catalog = Catalog::from_yaml(&yaml).expect("valid provider and model input");
    let base = &catalog.models()[&"test/base@1".parse().unwrap()];
    let child = &catalog.models()[&"test/child@1".parse().unwrap()];

    assert!(base.set.price.is_some());
    assert!(base.rules.contains_key("regional"));
    assert!(child.set.price.is_none());
    assert_eq!(
        child.rules.keys().map(String::as_str).collect::<Vec<_>>(),
        ["priority"]
    );
    assert_eq!(
        child.fallback[&compallm_core::catalog::Section::Price].len(),
        1
    );
}

#[test]
fn resolves_a_pinned_model_and_preserves_exact_rates() {
    let yaml = [PROVIDER, MODEL, CHILD].concat();
    let catalog = Catalog::from_yaml(&yaml).expect("valid provider and model input");
    let provider = &catalog.providers()[&"test/up@1".parse().unwrap()];
    assert_eq!(provider.metadata.id(), u64::MAX);
    assert_eq!(
        provider
            .set
            .config_url
            .as_ref()
            .and_then(compallm_core::catalog::ConfigUrl::url),
        Some("https://api.example.test/v1/models")
    );
    let base = &catalog.models()[&"test/base@1".parse().unwrap()];
    let child = &catalog.models()[&"test/child@1".parse().unwrap()];
    assert!(base.rules.contains_key("weekend"));
    assert!(!child.rules.contains_key("weekend"));
    assert!(child.base.is_none());
    assert_eq!(
        child.set.limits.as_ref().unwrap().output.unwrap().numeric(),
        Some(100)
    );
    let Rule::Active(local) = &child.rules["priority"] else {
        panic!("local rule must be active");
    };
    let Rule::Active(inherited) = &child.rules["regional"] else {
        panic!("inherited rule must be active");
    };
    assert!(local.priority > inherited.priority);
    assert_eq!(inherited.remove_price_rates, [Meter::OutputTokens]);
    let Some(Price::Rates(base_rates)) = &child.set.price else {
        panic!("expected default prices");
    };
    assert!(matches!(base_rates[&Meter::OutputTokens], Rate::Metered(_)));
    let Some(Price::Rates(rates)) = &local.set.price else {
        panic!("expected metered pricing");
    };
    let Rate::Metered(rate) = &rates[&Meter::InputTokens] else {
        panic!("input tokens must have a metered price");
    };
    assert_eq!(rate.amount.to_string(), "1.000000000000000000000001");
}

#[test]
fn local_price_supersedes_an_inherited_removal() -> anyhow::Result<()> {
    let local_price = r#"output: 100
  price:
    output_tokens:
      amount: '0.75'
      currency: USD
      per:
        quantity: '1000000'
        unit: token"#;
    let yaml = [PROVIDER, MODEL, CHILD]
        .concat()
        .replace("output: 100", local_price);
    let catalog = Catalog::from_yaml(&yaml)?;
    let child = &catalog.models()[&"test/child@1".parse().unwrap()];
    assert!(!child.rules.contains_key("regional"));
    Ok(())
}

#[test]
fn exports_authored_rules_and_pinned_revisions() -> anyhow::Result<()> {
    let source = [PROVIDER, MODEL, CHILD, "\nfallback:\n  price:\n    - use: test/base@1\n      fields: [input_tokens]\n      estimate: true\n"].concat();
    let yaml = Catalog::from_yaml(&source)?;
    let exported = yaml.to_yaml()?;
    let reparsed = Catalog::from_yaml(&exported)?;
    let base = &reparsed.models()[&"test/base@1".parse().unwrap()];
    let Rule::Active(regional) = &base.rules["regional"] else {
        panic!("regional rule must be active");
    };
    assert_eq!(regional.remove_price_rates, [Meter::OutputTokens]);
    let child = &reparsed.models()[&"test/child@1".parse().unwrap()];
    assert_eq!(
        child.authored().base.as_ref().unwrap().to_string(),
        "test/base@1"
    );
    assert!(matches!(child.authored().rules["weekend"], Rule::Remove(_)));
    assert_eq!(child.rules.len(), 1);
    assert!(child.set.price.is_none());
    Ok(())
}

#[test]
fn provider_logo_urls_preserve_browser_resolution() -> anyhow::Result<()> {
    for path in [
        "/assets/providers/example.svg",
        "https://storage.example.test/provider-logos/example.png",
    ] {
        let catalog = Catalog::from_yaml(&format!("{PROVIDER}  logoUrl: '{path}'\n"))?;
        let reparsed = Catalog::from_yaml(&catalog.to_yaml()?)?;
        let provider = &reparsed.providers()[&"test/up@1".parse().unwrap()];
        assert_eq!(provider.set.logo_url.as_deref(), Some(path));
    }
    for path in ["//external.test/logo.svg", "https:external.test/logo.svg"] {
        assert!(Catalog::from_yaml(&format!("{PROVIDER}  logoUrl: '{path}'\n")).is_err());
    }
    Ok(())
}

#[test]
fn bundled_catalog_can_be_exported_and_resolved_again() -> anyhow::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../libs/llms");
    let mut files = Vec::new();
    for directory in ["models", "providers"] {
        for entry in std::fs::read_dir(root.join(directory))? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "yaml")
            {
                let contents = std::fs::read_to_string(&path)?;
                files.push((path.display().to_string(), contents));
            }
        }
    }
    let original = Catalog::from_public_sources(
        files
            .iter()
            .map(|(name, source)| (name.as_str(), source.as_str())),
    )?;
    let reparsed = Catalog::from_yaml(&original.to_yaml()?)?;
    assert!(reparsed.models().len() > 1_024);
    assert!(original.providers().keys().eq(reparsed.providers().keys()));
    assert!(original.models().iter().all(|(reference, model)| {
        reparsed.models().get(reference).is_some_and(|after| {
            model.set == after.set && model.authored().base == after.authored().base
        })
    }));
    assert_eq!(original.models().len(), reparsed.models().len());
    Ok(())
}

#[test]
fn rejects_invalid_catalog_revisions() {
    let seed = [PROVIDER, MODEL, CHILD].concat();
    let invalid = [
        seed.replace(
            "https://api.example.test/v1/models",
            "https://user:secret@api.example.test/v1/models",
        ),
        seed.replace("weekend: false", "weekend: true"),
        seed.replace("test/up@1", "test/up@2"),
        seed.replace("use: test/base@1", "use: test/child@1"),
        seed.replace("unit: token", "unit: image"),
        seed.replacen("currency: USD", "creditUnit: databricks_dbu", 1),
        seed.replace(
            "removePriceRates: [output_tokens]",
            "removePriceRates: [output_tokens, output_tokens]",
        ),
        seed.replace("when: request.batch", "when: request.batch =="),
        seed.replace("output: 100", "output: null"),
        seed.replace("output: 100", "output: 100\n    outputMin: 101"),
        seed.replace("output: 100", "output: 100\n    outputDefault: 64"),
        seed.replace("output: 100", "output: 100\n    output: 101"),
        format!(
            "{seed}\nfallback:\n  price:\n    - use: test/child@1\n      fields: [input_tokens]\n"
        ),
    ];
    for yaml in invalid {
        assert!(Catalog::from_yaml(&yaml).is_err());
    }
}

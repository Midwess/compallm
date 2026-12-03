use compallm_core::catalog::{Catalog, Meter, Price, Rate, Rule, parse_documents};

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
    set:
      price:
        input_tokens:
          amount: '0.15'
          currency: USD
          per:
            quantity: '1000000'
            unit: token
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

fn compile(yaml: &str) -> anyhow::Result<Catalog> {
    Catalog::try_from(parse_documents(yaml)?)
}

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
    let catalog = compile(&yaml).expect("valid provider and model input");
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
    let catalog = compile(&yaml).expect("valid provider and model input");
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
    let Some(Price::Rates(rates)) = &local.set.price else {
        panic!("expected metered pricing");
    };
    let Rate::Metered(rate) = &rates[&Meter::InputTokens] else {
        panic!("input tokens must have a metered price");
    };
    assert_eq!(rate.amount.to_string(), "1.000000000000000000000001");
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
        seed.replace("when: request.batch", "when: request.batch =="),
        seed.replace("output: 100", "output: null"),
        seed.replace("output: 100", "output: 100\n    outputMin: 101"),
        seed.replace("output: 100", "output: 100\n    outputDefault: 64"),
        seed.replace("output: 100", "output: 100\n    output: 101"),
    ];
    for yaml in invalid {
        assert!(compile(&yaml).is_err());
    }
}

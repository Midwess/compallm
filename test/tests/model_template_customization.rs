use compallm_core::{
    catalog::ModelCatalog, catalog::configuration::*, integrated::IntegratedModel,
};
use serde_json::json;

fn template() -> ModelCatalog {
    let price = CapabilityPricing::Usage(CapabilityUsagePricing::Fixed(CapabilityRates::Token(
        CapabilityTokenRate {
            rate: Rate {
                amount: Some("0.125000000000000001".parse().unwrap()),
                currency: Some("USD".into()),
                quantity: Some(1_000_000),
            },
            cache: Some(CachePricing::Unsupported),
        },
    )));
    ModelCatalog{revision_id:None,custom_fields:Default::default(),id:"test".into(),provider_catalog_id:"openai".into(),research_id:Some("research".into()),name:"original".into(),display_name:None,description:None,service_kind:Some(ServiceKind::Llm),connections:[(Protocol::Openai,serde_json::from_value(json!({"baseUrl":"https://api.example/v1","path":"/chat/completions","timeoutMs":30000,"authentication":{"type":"api_key","configuration":{"placement":{"apiKeyHeader":{"name":"Authorization","prefix":"Bearer "}},"requiredInputs":[]}},"endpoint":{"mode":"fixed","urlTemplate":null,"requiredInputs":[]}})).unwrap())].into(),headers:Default::default(),body_defaults:Default::default(),text:TextCapabilities{input:CapabilitySupport::supported(TextInput{max_tokens:Some(128000)},Some(price.clone())),output:CapabilitySupport::supported(TextGeneration{max_tokens:Some(16000),thinking:CapabilitySupport::supported(Thinking{budget:Some(ThinkingBudget{min_tokens:Some(100),max_tokens:10000}),..Default::default()},None)},Some(price))},vision:Default::default(),pdf:Default::default(),audio:Default::default(),video:Default::default(),image_generation:Default::default(),tools:Default::default(),structured_output:Default::default(),search:Default::default(),limits:ModelLimits{context_tokens:Some(128000),..Default::default()},billing:None,route_selection:None,price_book_id:None,operation_kinds:Vec::new(),request_parameters:Default::default(),schedules:Default::default(),rules:Vec::new()}
}
#[test]
fn private_edits_preserve_unexposed_configuration_and_restore_individual_defaults() {
    let original = template();
    let mut personal = original.clone();
    personal.name = "custom-name".into();
    personal.set_token_limits(Some(256000), Some(200000), Some(64000), Some(&original));
    personal.validate_configuration().unwrap();
    assert_eq!(personal.text.input.pricing(), original.text.input.pricing());
    assert_eq!(
        personal.text.output.configuration().unwrap().thinking,
        original.text.output.configuration().unwrap().thinking
    );
    personal.set_token_limits(None, None, None, Some(&original));
    personal.validate_configuration().unwrap();
    assert_eq!(personal.limits, original.limits);
    assert_eq!(personal.text, original.text);
    assert_eq!(personal.name, "custom-name");
}
#[test]
fn creating_a_configured_model_copies_configuration_independently_of_future_template_edits() {
    let mut original = template();
    let configured = IntegratedModel::try_from((&original, Protocol::Openai)).unwrap();
    original.set_input_price(Some("1.75".parse().unwrap()), None);
    original.validate_configuration().unwrap();
    assert_ne!(
        configured.catalog().text.input.pricing(),
        original.text.input.pricing()
    );
    assert_eq!(
        configured.catalog().text.input.pricing(),
        template().text.input.pricing()
    );
    assert_eq!(configured.catalog().id, "test");
}

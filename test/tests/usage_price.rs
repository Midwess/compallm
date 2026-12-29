use compallm_core::catalog::{Price, TokenUsage};
use serde_json::json;

#[test]
fn facing_quote_uses_separate_cache_rates_without_double_counting_input() -> anyhow::Result<()> {
    let rate = |amount: &str| json!({"amount": amount, "per": {"quantity": "1000000", "unit": "token"}, "currency": "USD"});
    let price: Price = serde_json::from_value(json!({
        "uncached_input_tokens": rate("2"),
        "cache_read_tokens": rate("0.5"),
        "cache_write_tokens": rate("3"),
        "output_tokens": rate("4"),
    }))?;
    let usage = TokenUsage {
        input_tokens: 100,
        output_tokens: 20,
        total_tokens: 120,
        cached_input_tokens: Some(30),
        cache_creation_input_tokens: Some(10),
        ..TokenUsage::default()
    };
    let (amount, estimated) = price
        .quote_text_usage_usd(usage)
        .expect("supported USD token price");
    assert_eq!(amount.normalize().to_string(), "0.000245");
    assert!(!estimated);
    assert!(
        price
            .quote_text_usage_usd(TokenUsage {
                cached_input_tokens: None,
                ..usage
            })
            .is_none()
    );
    assert!(
        price
            .quote_text_usage_usd(TokenUsage {
                cached_input_tokens: Some(101),
                ..usage
            })
            .is_none()
    );
    Ok(())
}

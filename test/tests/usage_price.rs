use compallm_core::catalog::{Meter, Price, PromptBand, Rate, TokenPrice, TokenPriceSchedule};
use compallm_postgres::{
    Migrator,
    catalog::usage_pricing::{PriceBooks, with_prices},
};
use sea_orm::{
    ConnectionTrait, ExprTrait,
    sea_query::{Alias, Expr, Query},
};
use sea_orm_migration::MigratorTrait;
use serde_json::json;

fn rate(amount: &str) -> serde_json::Value {
    json!({"amount": amount, "per": {"quantity": "1000000", "unit": "token"}, "currency": "USD"})
}

fn amount(price: &TokenPrice, meter: Meter) -> Option<String> {
    let Price::Rates(rates) = &price.base else {
        return None;
    };
    rates.get(&meter).and_then(metered_amount)
}

fn metered_amount(rate: &Rate) -> Option<String> {
    match rate {
        Rate::Metered(rate) => Some(rate.amount.to_string()),
        Rate::Unknown(_) => None,
    }
}

#[test]
fn prompt_size_selects_the_rate_of_every_token() -> anyhow::Result<()> {
    let price = |rates: serde_json::Value, cache_write_1h: Option<&str>| {
        anyhow::Ok(TokenPrice {
            base: serde_json::from_value(rates)?,
            cache_write_1h: cache_write_1h
                .map(|amount| serde_json::from_value(rate(amount)))
                .transpose()?,
            cache_write_12h: None,
        })
    };
    let band = |min_input_tokens, max_input_tokens, price| PromptBand {
        min_input_tokens,
        max_input_tokens,
        price,
    };
    let base = json!({
        "uncached_input_tokens": rate("2"),
        "cache_read_tokens": rate("0.5"),
        "output_tokens": rate("4"),
    });
    let schedule = TokenPriceSchedule::new(
        price(base, None)?,
        vec![
            band(
                501,
                None,
                price(json!({"uncached_input_tokens": rate("20")}), None)?,
            ),
            band(
                101,
                None,
                price(
                    json!({"uncached_input_tokens": rate("10"), "output_tokens": rate("8")}),
                    Some("30"),
                )?,
            ),
        ],
    );
    for (input_tokens, input, output, cache_write_1h) in [
        (100, "2", "4", None),
        (101, "10", "8", Some("30")),
        // The higher band has its own input rate only.
        (501, "20", "8", Some("30")),
    ] {
        let price = schedule.at(input_tokens);
        assert_eq!(
            amount(&price, Meter::UncachedInputTokens).as_deref(),
            Some(input)
        );
        assert_eq!(
            amount(&price, Meter::CacheReadTokens).as_deref(),
            Some("0.5")
        );
        assert_eq!(amount(&price, Meter::OutputTokens).as_deref(), Some(output));
        assert_eq!(
            price
                .cache_write_1h
                .as_ref()
                .and_then(metered_amount)
                .as_deref(),
            cache_write_1h
        );
    }

    let unknown = price(json!("unknown"), None)?;
    let rates = json!({"uncached_input_tokens": rate("2"), "output_tokens": rate("4")});
    let ranges = TokenPriceSchedule::new(unknown, vec![band(1, Some(100), price(rates, None)?)]);
    assert!(amount(&ranges.at(100), Meter::OutputTokens).is_some());
    assert_eq!(amount(&ranges.at(101), Meter::OutputTokens), None);
    Ok(())
}

#[tokio::test]
#[ignore = "requires COMPALLM_TEST_DATABASE_URL for a disposable PostgreSQL database; applies migrations"]
async fn catalog_rules_supply_prompt_size_and_lifetime_rates() -> anyhow::Result<()> {
    let database = sea_orm::Database::connect(std::env::var("COMPALLM_TEST_DATABASE_URL")?).await?;
    Migrator::up(&database, None).await?;
    let book = Expr::col(Alias::new("price_book_id"));
    let models = [("openai", "gpt-5-6-sol"), ("dashscope", "qwen-flash")];
    let rows = database
        .query_all(&with_prices(
            Query::select()
                .expr_as(Expr::val(1_i64), "organization_id")
                .expr_as(Expr::col(Alias::new("resource_key")), "model")
                .expr_as(book.clone(), "price_book_id")
                .expr_as(book.clone(), "provider_price_book_id")
                .from(Alias::new("catalog_models"))
                .and_where(
                    Expr::tuple([
                        Expr::col(Alias::new("namespace")),
                        Expr::col(Alias::new("resource_key")),
                    ])
                    .in_tuples(models),
                )
                .and_where(book.is_not_null())
                .take(),
        ))
        .await?;
    let books = PriceBooks::try_from(rows.as_slice())?;
    for (model, input_tokens, input, output, cache_write_12h) in [
        ("gpt-5-6-sol", 272_000, "5", "30", Some("12.5")),
        ("gpt-5-6-sol", 272_001, "10", "45", Some("25")),
        // The catalog lists only ranges for this model.
        ("qwen-flash", 256_000, "0.05", "0.4", None),
        ("qwen-flash", 256_001, "0.25", "2", None),
    ] {
        let mut book = None;
        for row in &rows {
            if row.try_get::<Option<String>>("", "model")?.as_deref() == Some(model) {
                book = row.try_get("", "price_book_id")?;
            }
        }
        let price = books
            .route_prices(1, None, book)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?
            .provider
            .ok_or_else(|| anyhow::anyhow!("{model} has no price"))?
            .at(input_tokens);
        assert!(
            books
                .route_prices(2, None, book)
                .is_ok_and(|prices| prices.provider.is_none())
        );
        let input_amount = amount(&price, Meter::UncachedInputTokens)
            .or_else(|| amount(&price, Meter::InputTokens));
        assert_eq!(input_amount.as_deref(), Some(input), "{model}");
        assert_eq!(
            amount(&price, Meter::OutputTokens).as_deref(),
            Some(output),
            "{model}"
        );
        assert_eq!(
            price
                .cache_write_12h
                .as_ref()
                .and_then(metered_amount)
                .as_deref(),
            cache_write_12h,
            "{model}"
        );
    }
    Ok(())
}

use sea_orm_migration::{
    prelude::*,
    sea_query::{ColumnType, TableCreateStatement},
};

pub(super) fn tables() -> [TableCreateStatement; 12] {
    [
        catalog_sources(),
        price_books(),
        price_rates(),
        catalog_providers(),
        catalog_models(),
        model_capabilities(),
        integrated_providers(),
        integrated_provider_models(),
        models(),
        rules(),
        default_sources(),
        model_router(),
    ]
}

fn catalog_sources() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("catalog_sources"))
        .col(
            ColumnDef::new("id")
                .decimal_len(20, 0)
                .not_null()
                .primary_key()
                .default(Expr::cust("nextval('public.catalog_row_id_seq'::regclass)")),
        )
        .col(ColumnDef::new("name").text().not_null())
        .col(
            ColumnDef::new("details")
                .json_binary()
                .not_null()
                .default(Expr::cust("'{}'::jsonb")),
        )
        .col(ColumnDef::new("notes").text())
        .check(Expr::cust("jsonb_typeof(details) = 'object'"))
        .check(Expr::cust("id BETWEEN 1 AND 18446744073709551615"))
        .to_owned()
}

fn price_books() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("price_books"))
        .col(
            ColumnDef::new("id")
                .decimal_len(20, 0)
                .not_null()
                .primary_key()
                .default(Expr::cust("nextval('public.catalog_row_id_seq'::regclass)")),
        )
        .col(ColumnDef::new("name").text().not_null())
        .col(ColumnDef::new("organization_id").big_integer())
        .col(ColumnDef::new("user_id").big_integer())
        .col(
            ColumnDef::new("billing_kind")
                .custom("billing_kind")
                .not_null()
                .default("unknown"),
        )
        .col(
            ColumnDef::new("explicit_unknown")
                .boolean()
                .not_null()
                .default(false),
        )
        .col(ColumnDef::new("source_id").decimal_len(20, 0))
        .check(Expr::cust("user_id IS NULL OR organization_id IS NOT NULL"))
        .check(Expr::cust("btrim(name) <> ''"))
        .check(Expr::cust("id BETWEEN 1 AND 18446744073709551615"))
        .foreign_key(&mut reference(
            "tariff_source",
            "price_books",
            "source_id",
            "catalog_sources",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "price_books_organization",
            "price_books",
            "organization_id",
            "organizations",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "price_books_user",
            "price_books",
            "user_id",
            "users",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .to_owned()
}

fn price_rates() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("price_rates"))
        .col(ColumnDef::new("id").decimal_len(20, 0).not_null().primary_key().default(Expr::cust("nextval('public.catalog_row_id_seq'::regclass)")))
        .col(ColumnDef::new("price_book_id").decimal_len(20, 0).not_null())
        .col(ColumnDef::new("meter").custom("usage_meter").not_null())
        .col(ColumnDef::new("kind").custom("price_rate_kind").not_null().default("metered"))
        .col(ColumnDef::new("amount").decimal())
        .col(ColumnDef::new("per_quantity").decimal())
        .col(ColumnDef::new("unit").custom("billing_unit"))
        .col(ColumnDef::new("currency").custom("currency_code"))
        .col(ColumnDef::new("credit_unit").custom("pricing_credit_unit"))
        .col(ColumnDef::new("covered_by_meter").custom("usage_meter"))
        .col(ColumnDef::new("estimate").boolean().not_null().default(false))
        .col(ColumnDef::new("source_id").decimal_len(20, 0))
        .col(ColumnDef::new("note").text())
        .check(Expr::cust("(kind = 'metered' AND amount IS NOT NULL AND amount >= 0 AND amount < 'Infinity'::numeric AND per_quantity IS NOT NULL AND per_quantity > 0 AND per_quantity < 'Infinity'::numeric AND num_nonnulls(currency, credit_unit) = 1 AND covered_by_meter IS NULL) OR (kind IN ('unknown', 'covered_by_meter') AND num_nonnulls(amount, per_quantity, unit, currency, credit_unit) = 0 AND ((kind = 'covered_by_meter') = (covered_by_meter IS NOT NULL)))"))
        .check(Expr::cust("covered_by_meter IS NULL OR meter <> covered_by_meter"))
        .check(Expr::cust("kind <> 'metered' OR (unit IS NOT NULL) = (meter IN ('document_tokens', 'perception_requests'))"))
        .check(Expr::cust("id BETWEEN 1 AND 18446744073709551615"))
        .foreign_key(&mut reference("book_rates", "price_rates", "price_book_id", "price_books", "id", ForeignKeyAction::Cascade))
        .foreign_key(&mut reference("rate_evidence", "price_rates", "source_id", "catalog_sources", "id", ForeignKeyAction::Restrict))
        .to_owned()
}

fn catalog_providers() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("catalog_providers"))
        .col(
            ColumnDef::new("id")
                .decimal_len(20, 0)
                .not_null()
                .primary_key()
                .default(Expr::cust("nextval('public.catalog_row_id_seq'::regclass)")),
        )
        .col(ColumnDef::new("resource_id").decimal_len(20, 0).not_null())
        .col(ColumnDef::new("namespace").text().not_null())
        .col(ColumnDef::new("resource_key").text().not_null())
        .col(ColumnDef::new("revision").decimal_len(20, 0).not_null())
        .col(
            ColumnDef::new("set_fields")
                .array(ColumnType::Text)
                .not_null(),
        )
        .col(ColumnDef::new("organization_id").big_integer())
        .col(ColumnDef::new("user_id").big_integer())
        .col(ColumnDef::new("based_on_id").decimal_len(20, 0))
        .col(ColumnDef::new("use_id").decimal_len(20, 0))
        .col(ColumnDef::new("definition").json_binary())
        .col(ColumnDef::new("name").text().not_null())
        .col(ColumnDef::new("description").text())
        .col(ColumnDef::new("logo_url").text())
        .col(ColumnDef::new("connection").json_binary().not_null())
        .col(ColumnDef::new("config_url").text())
        .col(
            ColumnDef::new("headers")
                .json_binary()
                .not_null()
                .default(Expr::cust("'{}'::jsonb")),
        )
        .col(
            ColumnDef::new("authentication_options")
                .json_binary()
                .not_null()
                .default(Expr::cust("'[]'::jsonb")),
        )
        .col(ColumnDef::new("source_id").decimal_len(20, 0))
        .check(Expr::cust("user_id IS NULL OR organization_id IS NOT NULL"))
        .check(Expr::cust("based_on_id IS NULL OR based_on_id <> id"))
        .check(Expr::cust(
            "use_id IS NULL OR (use_id <> id AND definition IS NOT NULL)",
        ))
        .check(Expr::cust(
            "definition IS NULL OR jsonb_typeof(definition) = 'object'",
        ))
        .check(Expr::cust(
            "btrim(namespace) <> '' AND btrim(resource_key) <> '' AND btrim(name) <> ''",
        ))
        .check(Expr::cust("jsonb_typeof(connection) = 'object'"))
        .check(Expr::cust("jsonb_typeof(headers) = 'object'"))
        .check(Expr::cust("jsonb_typeof(authentication_options) = 'array'"))
        .check(Expr::cust("id BETWEEN 1 AND 18446744073709551615"))
        .check(Expr::cust("resource_id BETWEEN 1 AND 18446744073709551615"))
        .check(Expr::cust("revision BETWEEN 1 AND 18446744073709551615"))
        .foreign_key(&mut reference(
            "provider_origin",
            "catalog_providers",
            "based_on_id",
            "catalog_providers",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "provider_source",
            "catalog_providers",
            "source_id",
            "catalog_sources",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "catalog_providers_organization",
            "catalog_providers",
            "organization_id",
            "organizations",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "catalog_providers_user",
            "catalog_providers",
            "user_id",
            "users",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .to_owned()
}

fn catalog_models() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("catalog_models"))
        .col(ColumnDef::new("id").decimal_len(20, 0).not_null().primary_key().default(Expr::cust("nextval('public.catalog_row_id_seq'::regclass)")))
        .col(ColumnDef::new("provider_id").decimal_len(20, 0).not_null())
        .col(ColumnDef::new("resource_id").decimal_len(20, 0).not_null())
        .col(ColumnDef::new("namespace").text().not_null())
        .col(ColumnDef::new("resource_key").text().not_null())
        .col(ColumnDef::new("revision").decimal_len(20, 0).not_null())
        .col(ColumnDef::new("set_fields").array(ColumnType::Text).not_null())
        .col(ColumnDef::new("organization_id").big_integer())
        .col(ColumnDef::new("user_id").big_integer())
        .col(ColumnDef::new("based_on_id").decimal_len(20, 0))
        .col(ColumnDef::new("use_id").decimal_len(20, 0))
        .col(ColumnDef::new("definition").json_binary())
        .col(ColumnDef::new("upstream_model_id").text().not_null())
        .col(ColumnDef::new("display_name").text())
        .col(ColumnDef::new("description").text())
        .col(ColumnDef::new("service_kind").custom("service_kind"))
        .col(ColumnDef::new("operations").array(ColumnType::custom("operation")))
        .col(ColumnDef::new("schedules").json_binary())
        .col(ColumnDef::new("reported_cost_adapter").text())
        .col(ColumnDef::new("conversion_credit_unit").custom("pricing_credit_unit"))
        .col(ColumnDef::new("conversion_amount").decimal())
        .col(ColumnDef::new("conversion_currency").custom("currency_code"))
        .col(ColumnDef::new("conversion_source_id").decimal_len(20, 0))
        .col(ColumnDef::new("connections").json_binary().not_null().default(Expr::cust("'{}'::jsonb")))
        .col(ColumnDef::new("headers").json_binary().not_null().default(Expr::cust("'{}'::jsonb")))
        .col(ColumnDef::new("body_defaults").json_binary().not_null().default(Expr::cust("'{}'::jsonb")))
        .col(ColumnDef::new("request_parameters").json_binary().not_null().default(Expr::cust("'{}'::jsonb")))
        .col(ColumnDef::new("price_book_id").decimal_len(20, 0))
        .col(ColumnDef::new("source_id").decimal_len(20, 0))
        .col(ColumnDef::new("listed").boolean().not_null().default(false))
        .col(ColumnDef::new("context_window").big_integer())
        .col(ColumnDef::new("max_input_tokens").big_integer())
        .col(ColumnDef::new("max_output_tokens").big_integer())
        .col(ColumnDef::new("min_output_tokens").big_integer())
        .check(Expr::cust("user_id IS NULL OR organization_id IS NOT NULL"))
        .check(Expr::cust("based_on_id IS NULL OR based_on_id <> id"))
        .check(Expr::cust("use_id IS NULL OR (use_id <> id AND definition IS NOT NULL)"))
        .check(Expr::cust("definition IS NULL OR jsonb_typeof(definition) = 'object'"))
        .check(Expr::cust("btrim(namespace) <> '' AND btrim(resource_key) <> '' AND btrim(upstream_model_id) <> ''"))
        .check(Expr::cust("jsonb_typeof(connections) = 'object' AND jsonb_typeof(headers) = 'object' AND jsonb_typeof(body_defaults) = 'object'"))
        .check(Expr::cust("jsonb_typeof(request_parameters) = 'object'"))
        .check(Expr::cust("schedules IS NULL OR jsonb_typeof(schedules) = 'object'"))
        .check(Expr::cust("num_nonnulls(conversion_credit_unit, conversion_amount, conversion_currency) IN (0, 3)"))
        .check(Expr::cust("conversion_amount IS NULL OR (conversion_amount > 0 AND conversion_amount < 'Infinity'::numeric)"))
        .check(Expr::cust("context_window IS NULL OR (max_input_tokens IS NULL OR max_input_tokens <= context_window) AND (max_output_tokens IS NULL OR max_output_tokens <= context_window)"))
        .check(Expr::cust("min_output_tokens IS NULL OR (max_output_tokens IS NULL OR min_output_tokens <= max_output_tokens)"))
        .check(Expr::cust("context_window BETWEEN 1 AND 4294967295"))
        .check(Expr::cust("max_input_tokens BETWEEN 1 AND 4294967295"))
        .check(Expr::cust("max_output_tokens BETWEEN 1 AND 4294967295"))
        .check(Expr::cust("min_output_tokens BETWEEN 1 AND 4294967295"))
        .check(Expr::cust("id BETWEEN 1 AND 18446744073709551615"))
        .check(Expr::cust("resource_id BETWEEN 1 AND 18446744073709551615"))
        .check(Expr::cust("revision BETWEEN 1 AND 18446744073709551615"))
        .foreign_key(&mut reference("model_provider", "catalog_models", "provider_id", "catalog_providers", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("conversion_source", "catalog_models", "conversion_source_id", "catalog_sources", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("model_origin", "catalog_models", "based_on_id", "catalog_models", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("model_pricing", "catalog_models", "price_book_id", "price_books", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("model_source", "catalog_models", "source_id", "catalog_sources", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("catalog_models_organization", "catalog_models", "organization_id", "organizations", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("catalog_models_user", "catalog_models", "user_id", "users", "id", ForeignKeyAction::Restrict))
        .to_owned()
}

fn model_capabilities() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("model_capabilities"))
        .col(ColumnDef::new("model_id").decimal_len(20, 0).not_null())
        .col(ColumnDef::new("capability").custom("capability").not_null())
        .col(
            ColumnDef::new("configuration")
                .json_binary()
                .not_null()
                .default(Expr::cust("'{}'::jsonb")),
        )
        .primary_key(
            Index::create()
                .name("model_capabilities_pk")
                .col("model_id")
                .col("capability"),
        )
        .check(Expr::cust("jsonb_typeof(configuration) = 'object'"))
        .foreign_key(&mut reference(
            "supported_capabilities",
            "model_capabilities",
            "model_id",
            "catalog_models",
            "id",
            ForeignKeyAction::Cascade,
        ))
        .to_owned()
}

fn integrated_providers() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("integrated_providers"))
        .col(ColumnDef::new("id").big_integer().not_null().primary_key())
        .col(ColumnDef::new("organization_id").big_integer().not_null())
        .col(ColumnDef::new("name").text().not_null())
        .col(
            ColumnDef::new("provider_catalog_id")
                .decimal_len(20, 0)
                .not_null(),
        )
        .col(ColumnDef::new("credentials").text())
        .check(Expr::cust("btrim(name) <> ''"))
        .check(Expr::cust("id > 0"))
        .foreign_key(&mut reference(
            "integrated_provider_configuration",
            "integrated_providers",
            "provider_catalog_id",
            "catalog_providers",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "integrated_providers_organization",
            "integrated_providers",
            "organization_id",
            "organizations",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .to_owned()
}

fn integrated_provider_models() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("integrated_provider_models"))
        .col(ColumnDef::new("id").big_integer().not_null().primary_key())
        .col(
            ColumnDef::new("integrated_provider_id")
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new("model_catalog_id")
                .decimal_len(20, 0)
                .not_null(),
        )
        .check(Expr::cust("id > 0"))
        .foreign_key(&mut reference(
            "integrated_model_owner",
            "integrated_provider_models",
            "integrated_provider_id",
            "integrated_providers",
            "id",
            ForeignKeyAction::Cascade,
        ))
        .foreign_key(&mut reference(
            "integrated_model_configuration",
            "integrated_provider_models",
            "model_catalog_id",
            "catalog_models",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .to_owned()
}

fn models() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("models"))
        .col(ColumnDef::new("id").big_integer().not_null().primary_key())
        .col(ColumnDef::new("resource_id").decimal_len(20, 0).not_null())
        .col(ColumnDef::new("namespace").text().not_null())
        .col(ColumnDef::new("resource_key").text().not_null())
        .col(ColumnDef::new("revision").decimal_len(20, 0).not_null())
        .col(
            ColumnDef::new("set_fields")
                .array(ColumnType::Text)
                .not_null(),
        )
        .col(ColumnDef::new("organization_id").big_integer().not_null())
        .col(ColumnDef::new("name").text().not_null())
        .col(ColumnDef::new("model_catalog_id").decimal_len(20, 0))
        .col(ColumnDef::new("price_book_id").decimal_len(20, 0))
        .col(ColumnDef::new("enabled").boolean().not_null().default(true))
        .col(ColumnDef::new("selection_strategy").custom("selection_strategy"))
        .col(ColumnDef::new("required_capabilities").array(ColumnType::custom("capability")))
        .col(ColumnDef::new("retry_errors").array(ColumnType::custom("retry_error")))
        .col(ColumnDef::new("max_attempts").integer())
        .col(ColumnDef::new("retries_per_target").integer())
        .col(ColumnDef::new("timeout_ms").integer())
        .col(ColumnDef::new("after_response_started").custom("retry_after_response_started"))
        .col(ColumnDef::new("unknown_cost_policy").custom("unknown_cost_policy"))
        .col(ColumnDef::new("estimated_cost_policy").custom("estimated_cost_policy"))
        .index(
            Index::create()
                .name("models_organization_id_id_unique")
                .col("organization_id")
                .col("id")
                .unique(),
        )
        .check(Expr::cust("btrim(name) <> ''"))
        .check(Expr::cust("resource_id <= 9223372036854775807"))
        .check(Expr::cust("max_attempts > 0"))
        .check(Expr::cust("retries_per_target >= 0"))
        .check(Expr::cust("timeout_ms > 0"))
        .check(Expr::cust("id > 0"))
        .check(Expr::cust("resource_id BETWEEN 1 AND 18446744073709551615"))
        .check(Expr::cust("revision BETWEEN 1 AND 18446744073709551615"))
        .foreign_key(&mut reference(
            "logical_model_configuration",
            "models",
            "model_catalog_id",
            "catalog_models",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "selling_prices",
            "models",
            "price_book_id",
            "price_books",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(&mut reference(
            "models_organization",
            "models",
            "organization_id",
            "organizations",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .to_owned()
}

fn rules() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("rules"))
        .col(
            ColumnDef::new("id")
                .decimal_len(20, 0)
                .not_null()
                .primary_key()
                .default(Expr::cust("nextval('public.catalog_row_id_seq'::regclass)")),
        )
        .col(ColumnDef::new("catalog_provider_id").decimal_len(20, 0))
        .col(ColumnDef::new("catalog_model_id").decimal_len(20, 0))
        .col(ColumnDef::new("model_id").big_integer())
        .col(ColumnDef::new("name").text().not_null())
        .col(ColumnDef::new("priority").integer().not_null().default(0))
        .col(ColumnDef::new("when_cel").text().not_null())
        .col(
            ColumnDef::new("then_changes")
                .json_binary()
                .not_null()
                .default(Expr::cust("'{}'::jsonb")),
        )
        .col(ColumnDef::new("then_price_book_id").decimal_len(20, 0))
        .index(
            Index::create()
                .name("rules_model_owner_id_unique")
                .col("model_id")
                .col("id")
                .unique(),
        )
        .check(Expr::cust(
            "num_nonnulls(catalog_provider_id, catalog_model_id, model_id) = 1",
        ))
        .check(Expr::cust("btrim(when_cel) <> ''"))
        .check(Expr::cust("jsonb_typeof(then_changes) = 'object'"))
        .check(Expr::cust("id BETWEEN 1 AND 18446744073709551615"))
        .foreign_key(&mut reference(
            "provider_rules",
            "rules",
            "catalog_provider_id",
            "catalog_providers",
            "id",
            ForeignKeyAction::Cascade,
        ))
        .foreign_key(&mut reference(
            "catalog_model_rules",
            "rules",
            "catalog_model_id",
            "catalog_models",
            "id",
            ForeignKeyAction::Cascade,
        ))
        .foreign_key(&mut reference(
            "logical_model_rules",
            "rules",
            "model_id",
            "models",
            "id",
            ForeignKeyAction::Cascade,
        ))
        .foreign_key(&mut reference(
            "rule_prices",
            "rules",
            "then_price_book_id",
            "price_books",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .to_owned()
}

fn default_sources() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("default_sources"))
        .col(ColumnDef::new("id").decimal_len(20, 0).not_null().primary_key().default(Expr::cust("nextval('public.catalog_row_id_seq'::regclass)")))
        .col(ColumnDef::new("catalog_provider_id").decimal_len(20, 0))
        .col(ColumnDef::new("catalog_model_id").decimal_len(20, 0))
        .col(ColumnDef::new("model_id").big_integer())
        .col(ColumnDef::new("price_book_id").decimal_len(20, 0))
        .col(ColumnDef::new("section").custom("fallback_section").not_null())
        .col(ColumnDef::new("position").integer().not_null())
        .col(ColumnDef::new("kind").custom("fallback_source_kind").not_null())
        .col(ColumnDef::new("source_catalog_provider_id").decimal_len(20, 0))
        .col(ColumnDef::new("source_catalog_model_id").decimal_len(20, 0))
        .col(ColumnDef::new("source_model_id").big_integer())
        .col(ColumnDef::new("source_price_book_id").decimal_len(20, 0))
        .col(ColumnDef::new("fields").array(ColumnType::Text))
        .col(ColumnDef::new("source_fields").array(ColumnType::Text))
        .col(ColumnDef::new("adapter").text())
        .col(ColumnDef::new("max_age_seconds").integer())
        .col(ColumnDef::new("estimate").boolean().not_null().default(false))
        .check(Expr::cust("num_nonnulls(catalog_provider_id, catalog_model_id, model_id, price_book_id) = 1"))
        .check(Expr::cust("position >= 0"))
        .check(Expr::cust("max_age_seconds > 0"))
        .check(Expr::cust("source_fields IS NULL OR (fields IS NOT NULL AND cardinality(fields) = cardinality(source_fields))"))
        .check(Expr::cust("(kind = 'definition' AND num_nonnulls(source_catalog_provider_id, source_catalog_model_id, source_model_id) = 1 AND source_price_book_id IS NULL AND adapter IS NULL AND max_age_seconds IS NULL) OR (kind = 'price_book' AND source_price_book_id IS NOT NULL AND num_nonnulls(source_catalog_provider_id, source_catalog_model_id, source_model_id, adapter, max_age_seconds) = 0) OR (kind = 'provider_metadata' AND adapter IS NOT NULL AND max_age_seconds IS NOT NULL AND num_nonnulls(source_catalog_provider_id, source_catalog_model_id, source_model_id, source_price_book_id) = 0)"))
        .check(Expr::cust("kind <> 'definition' OR (catalog_provider_id IS NOT NULL AND source_catalog_provider_id IS NOT NULL OR catalog_model_id IS NOT NULL AND source_catalog_model_id IS NOT NULL OR model_id IS NOT NULL AND source_model_id IS NOT NULL)"))
        .check(Expr::cust("id BETWEEN 1 AND 18446744073709551615"))
        .foreign_key(&mut reference("provider_default_sources", "default_sources", "catalog_provider_id", "catalog_providers", "id", ForeignKeyAction::Cascade))
        .foreign_key(&mut reference("catalog_model_default_sources", "default_sources", "catalog_model_id", "catalog_models", "id", ForeignKeyAction::Cascade))
        .foreign_key(&mut reference("logical_model_default_sources", "default_sources", "model_id", "models", "id", ForeignKeyAction::Cascade))
        .foreign_key(&mut reference("book_default_sources", "default_sources", "price_book_id", "price_books", "id", ForeignKeyAction::Cascade))
        .foreign_key(&mut reference("default_source_provider", "default_sources", "source_catalog_provider_id", "catalog_providers", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("default_source_catalog_model", "default_sources", "source_catalog_model_id", "catalog_models", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("default_source_model", "default_sources", "source_model_id", "models", "id", ForeignKeyAction::Restrict))
        .foreign_key(&mut reference("default_source_book", "default_sources", "source_price_book_id", "price_books", "id", ForeignKeyAction::Restrict))
        .to_owned()
}

fn model_router() -> TableCreateStatement {
    Table::create()
        .table(Alias::new("model_router"))
        .col(ColumnDef::new("id").big_integer().not_null().primary_key())
        .col(ColumnDef::new("model_id").big_integer().not_null())
        .col(ColumnDef::new("rule_id").decimal_len(20, 0))
        .col(ColumnDef::new("name").text().not_null())
        .col(
            ColumnDef::new("model_catalog_id")
                .decimal_len(20, 0)
                .not_null(),
        )
        .col(ColumnDef::new("target_id").big_integer().not_null())
        .col(ColumnDef::new("integrated_provider_model_id").big_integer())
        .col(ColumnDef::new("priority").integer())
        .col(ColumnDef::new("weight").decimal())
        .col(ColumnDef::new("enabled").boolean().not_null().default(true))
        .col(ColumnDef::new("organization_id").big_integer().not_null())
        .col(
            ColumnDef::new("integrated_provider_id")
                .big_integer()
                .not_null(),
        )
        .index(
            Index::create()
                .name("model_router_attempt_target_unique")
                .col("organization_id")
                .col("integrated_provider_id")
                .col("target_id")
                .col("id")
                .unique(),
        )
        .check(Expr::cust(
            "integrated_provider_model_id IS NULL OR integrated_provider_model_id = target_id",
        ))
        .check(Expr::cust("btrim(name) <> ''"))
        .check(Expr::cust("priority >= 0"))
        .check(Expr::cust("weight >= 0 AND weight < 'Infinity'::numeric"))
        .check(Expr::cust("id > 0"))
        .foreign_key(&mut reference(
            "installed_model_target",
            "model_router",
            "integrated_provider_model_id",
            "integrated_provider_models",
            "id",
            ForeignKeyAction::SetNull,
        ))
        .foreign_key(&mut reference(
            "target_configuration",
            "model_router",
            "model_catalog_id",
            "catalog_models",
            "id",
            ForeignKeyAction::Restrict,
        ))
        .foreign_key(
            ForeignKey::create()
                .name("model_router_model_scope")
                .from("model_router", ("organization_id", "model_id"))
                .to("models", ("organization_id", "id"))
                .on_delete(ForeignKeyAction::Cascade),
        )
        .foreign_key(
            ForeignKey::create()
                .name("model_router_rule_owner")
                .from("model_router", ("model_id", "rule_id"))
                .to("rules", ("model_id", "id"))
                .on_delete(ForeignKeyAction::Cascade),
        )
        .to_owned()
}

fn reference(
    name: &str,
    from_table: &str,
    from_column: &str,
    to_table: &str,
    to_column: &str,
    action: ForeignKeyAction,
) -> sea_orm_migration::sea_query::ForeignKeyCreateStatement {
    ForeignKey::create()
        .name(name)
        .from(Alias::new(from_table), Alias::new(from_column))
        .to(Alias::new(to_table), Alias::new(to_column))
        .on_delete(action)
        .to_owned()
}

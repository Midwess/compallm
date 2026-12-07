use sea_orm_migration::{
    prelude::*,
    sea_query::{Func, IndexColumn, IndexCreateStatement, IndexOrder, IndexType},
};

pub(super) async fn create(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    for table in ["catalog_providers", "catalog_models", "facing_models"] {
        manager
            .create_index(
                index(table, "revision_unique", &["resource_id", "revision"])
                    .unique()
                    .to_owned(),
            )
            .await?;
    }
    for table in ["catalog_providers", "catalog_models"] {
        manager
            .create_index(
                index(
                    table,
                    "scope_key_revision_unique",
                    &[
                        "organization_id",
                        "user_id",
                        "namespace",
                        "resource_key",
                        "revision",
                    ],
                )
                .unique()
                .nulls_not_distinct()
                .to_owned(),
            )
            .await?;
    }
    for (suffix, field) in [
        ("public_name_page", "name"),
        ("public_key_page", "resource_key"),
    ] {
        manager
            .create_index(
                index("catalog_providers", suffix, &[field, "id"])
                    .and_where(Expr::col(Alias::new("organization_id")).is_null())
                    .and_where(Expr::col(Alias::new("user_id")).is_null())
                    .to_owned(),
            )
            .await?;
    }
    manager
        .create_index(
            index(
                "facing_models",
                "scope_key_revision_unique",
                &["organization_id", "namespace", "resource_key", "revision"],
            )
            .unique()
            .to_owned(),
        )
        .await?;

    manager.create_index(index("model_capabilities", "token_limits_owner", &["model_id"])
        .unique().and_where(Expr::cust("num_nonnulls(context_window, max_input_tokens, max_output_tokens, min_output_tokens) > 0"))
        .to_owned()).await?;

    for (table, suffix, columns) in [
        (
            "price_rates",
            "book_meter_unique",
            &["price_book_id", "meter"][..],
        ),
        (
            "integrated_providers",
            "organization_id_name_unique",
            &["organization_id", "name"],
        ),
        (
            "integrated_models",
            "integration_model_unique",
            &["integrated_provider_id", "model_catalog_id"],
        ),
    ] {
        manager
            .create_index(
                index(table, suffix, columns)
                    .unique()
                    .nulls_not_distinct()
                    .to_owned(),
            )
            .await?;
    }

    for owner in [
        "catalog_provider_id",
        "catalog_model_id",
        "facing_model_revision_id",
        "price_book_id",
    ] {
        if owner != "price_book_id" {
            manager
                .create_index(
                    index("rules", &format!("{owner}_name_unique"), &[owner, "name"])
                        .unique()
                        .and_where(Expr::col(Alias::new(owner)).is_not_null())
                        .to_owned(),
                )
                .await?;
        }
        manager
            .create_index(
                index(
                    "default_sources",
                    &format!("{owner}_position_unique"),
                    &[owner, "section", "position"],
                )
                .unique()
                .and_where(Expr::col(Alias::new(owner)).is_not_null())
                .to_owned(),
            )
            .await?;
    }

    for (table, suffix, columns) in [
        ("price_books", "owner", &["organization_id", "user_id"][..]),
        (
            "model_capabilities",
            "capability_model",
            &["capability", "model_id"],
        ),
        (
            "catalog_models",
            "provider_model_revision",
            &["provider_id", "upstream_model_id", "revision"],
        ),
        (
            "catalog_models",
            "provider_scope_origin_revision",
            &[
                "provider_id",
                "organization_id",
                "user_id",
                "based_on_id",
                "revision",
            ],
        ),
        (
            "integrated_providers",
            "definition",
            &["provider_catalog_id"],
        ),
        ("integrated_models", "definition", &["model_catalog_id"]),
        (
            "router_routes",
            "integrated_model_idx",
            &["integrated_model_id"],
        ),
        (
            "router_routes",
            "order_idx",
            &["router_id", "priority", "id"],
        ),
        ("rules", "price_book", &["then_price_book_id"]),
    ] {
        manager.create_index(index(table, suffix, columns)).await?;
    }

    manager
        .create_index(
            index("rules", "router_unique", &["router_id"])
                .unique()
                .and_where(Expr::col(Alias::new("router_id")).is_not_null())
                .to_owned(),
        )
        .await?;

    manager
        .create_index(
            index(
                "catalog_models",
                "listed_provider_order",
                &["provider_id", "upstream_model_id", "id"],
            )
            .and_where(Expr::col(Alias::new("listed")).eq(true))
            .to_owned(),
        )
        .await?;

    manager
        .create_index(
            index(
                "facing_models",
                "scope_name_latest",
                &["organization_id", "name"],
            )
            .col((Alias::new("revision"), IndexOrder::Desc))
            .col((Alias::new("id"), IndexOrder::Asc))
            .to_owned(),
        )
        .await?;

    manager
        .get_connection()
        .execute_unprepared("CREATE EXTENSION IF NOT EXISTS pg_trgm")
        .await?;
    for (table, columns) in [
        ("catalog_providers", &["resource_key", "name"][..]),
        (
            "catalog_models",
            &["resource_key", "upstream_model_id", "display_name"],
        ),
    ] {
        let mut search = index(table, "search_trgm", &[]);
        search.index_type(IndexType::Custom(Alias::new("gin").into_iden()));
        for column in columns {
            let lower = Func::lower(Expr::col(Alias::new(*column)));
            search.col(IndexColumn::from(lower).with_operator_class(Alias::new("gin_trgm_ops")));
        }
        manager.create_index(search).await?;
    }
    Ok(())
}

fn index(table: &str, suffix: &str, columns: &[&str]) -> IndexCreateStatement {
    let mut statement = Index::create();
    statement
        .name(format!("{table}_{suffix}"))
        .table(Alias::new(table));
    for column in columns {
        statement.col(Alias::new(*column));
    }
    statement
}

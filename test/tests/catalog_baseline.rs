use std::collections::BTreeSet;

use compallm_core::{
    catalog::configuration::Protocol,
    catalog::{RetryAfterResponseStarted, RetryError, SelectionStrategy},
    facing_models::{
        FacingModel, FacingModelConfiguration,
        router::{Route, Router},
    },
    integrated::{IntegratedModel, IntegratedProvider, ProviderApiKey, ProviderCredentialCipher},
    persistent::{
        DbContext, facing_model::FacingModelRepository as _,
        integrated_provider::IntegratedProviderRepository as _, router::RouterRepository as _,
    },
};
use compallm_postgres::{
    Migrator,
    catalog::repository::CatalogRepository,
    postgres_connection::PostgresConnection,
    repository::{
        facing_model::FacingModelRepository, integrated_provider::IntegratedProviderRepository,
        router::RouterRepository,
    },
};
use compallm_query::{Pagination, Query as CatalogQuery};
use sea_orm::JoinType;
use sea_orm::{
    ConnectionTrait, Database, ExprTrait,
    sea_query::{Alias, Asterisk, Expr, Query},
};
use sea_orm_migration::{MigratorTrait, SchemaManager};
use std::sync::Arc;

#[tokio::test]
#[ignore = "requires CATALOG_BASELINE_EMPTY_URL for an empty, disposable PostgreSQL database"]
async fn catalog_migration_creates_rolls_back_and_reseeds() -> anyhow::Result<()> {
    let database = Database::connect(std::env::var("CATALOG_BASELINE_EMPTY_URL")?).await?;
    let schema = SchemaManager::new(&database);
    anyhow::ensure!(
        !schema.has_table("seaql_migrations").await? && !schema.has_table("organizations").await?,
        "the migration test requires an empty database"
    );
    let migrations = Migrator::migrations();
    let catalog_step = migrations
        .iter()
        .position(|migration| migration.name() == "m20261205_000001_create_catalog")
        .expect("catalog migration is registered");

    Migrator::up(&database, Some(u32::try_from(catalog_step + 1)?)).await?;
    assert!(schema.has_table("router_routes").await?);
    assert!(!schema.has_table("router_route_history").await?);
    assert!(
        !schema
            .has_column("catalog_models", "conversion_amount")
            .await?
    );
    assert!(!schema.has_column("price_rates", "credit_unit").await?);
    assert!(!schema.has_column("price_books", "billing_kind").await?);
    assert!(!schema.has_column("price_rates", "kind").await?);
    assert!(!schema.has_column("price_rates", "covered_by_meter").await?);
    assert!(!schema.has_column("facing_models", "timeout_ms").await?);
    assert!(schema.has_column("routers", "timeout_ms").await?);
    assert!(
        !schema
            .has_column("catalog_models", "context_window")
            .await?
    );
    assert!(!schema.has_table("model_router").await?);
    let original = seed_counts(&database).await?;
    assert_eq!(original, [196, 10119, 5775, 9180]);
    let original_logos = seeded_provider_logos(&database).await?;
    assert_eq!(original_logos.len(), usize::try_from(original[0])?);
    assert!(original_logos.contains(&(
        "openrouter".to_owned(),
        "/assets/providers/openrouter.svg".to_owned(),
    )));

    Migrator::down(&database, Some(1)).await?;
    assert!(!schema.has_table("catalog_models").await?);
    assert!(!schema.has_table("routers").await?);
    assert!(schema.has_table("organizations").await?);

    Migrator::up(&database, Some(1)).await?;
    assert_eq!(seed_counts(&database).await?, original);
    assert_eq!(seeded_provider_logos(&database).await?, original_logos);
    Ok(())
}

#[tokio::test]
#[ignore = "requires CATALOG_BASELINE_TEST_URL for a disposable database with migrations applied"]
async fn baseline_imports_all_catalog_resources_and_queries_two_pages() -> anyhow::Result<()> {
    let url = std::env::var("CATALOG_BASELINE_TEST_URL")?;
    let database = Arc::new(Database::connect(url).await?);
    assert!(
        Migrator::get_pending_migrations_read_only(database.as_ref())
            .await?
            .is_empty()
    );
    let before = seed_counts(database.as_ref()).await?;
    assert_eq!(before, [196, 10119, 5775, 9180]);

    let currency = Alias::new("currency");
    let currencies = database
        .query_all(
            &Query::select()
                .distinct()
                .expr_as(
                    Expr::col(currency.clone()).cast_as(Alias::new("text")),
                    currency.clone(),
                )
                .from(Alias::new("price_rates"))
                .and_where(Expr::col(currency).is_not_null())
                .to_owned(),
        )
        .await?;
    let currencies = currencies
        .iter()
        .map(|row| row.try_get::<String>("", "currency"))
        .collect::<Result<BTreeSet<_>, _>>()?;
    assert_eq!(
        currencies,
        BTreeSet::from(
            ["USD", "CNY", "INR", "chatgpt_credit", "databricks_dbu"].map(str::to_owned)
        )
    );

    let rules = Alias::new("rules");
    let prices = Alias::new("price_rates");
    let removals = Alias::new("remove_price_rates");
    let removal_list = Expr::col(removals.clone()).cast_as(Alias::new("text"));
    let rate_switches = database
        .query_all(
            &Query::select()
                .expr_as(removal_list.clone(), removals)
                .expr_as(
                    Expr::col(Alias::new("meter")).cast_as(Alias::new("text")),
                    Alias::new("meter"),
                )
                .from(rules.clone())
                .join(
                    JoinType::InnerJoin,
                    prices.clone(),
                    Expr::col((rules, Alias::new("then_price_book_id")))
                        .equals((prices, Alias::new("price_book_id"))),
                )
                .and_where(removal_list.ne("{}"))
                .and_where(Expr::col(Alias::new("amount")).is_not_null())
                .to_owned(),
        )
        .await?;
    assert_eq!(rate_switches.len(), 8);
    for row in rate_switches {
        let removed: String = row.try_get("", "remove_price_rates")?;
        let added: String = row.try_get("", "meter")?;
        assert!(matches!(
            (removed.as_str(), added.as_str()),
            ("{output_megapixels}", "output_megapixel_steps")
                | ("{output_pixels}", "output_images")
        ));
    }

    Migrator::up(database.as_ref(), None).await?;
    assert_eq!(seed_counts(database.as_ref()).await?, before);
    let parameter_row = database
        .query_one(
            &Query::select()
                .column(Alias::new("request_parameters"))
                .from(Alias::new("catalog_models"))
                .and_where(Expr::col(Alias::new("namespace")).eq("openai"))
                .and_where(Expr::col(Alias::new("resource_key")).eq("gpt-4o"))
                .to_owned(),
        )
        .await?
        .expect("seeded GPT-4o");
    let parameters: serde_json::Value = parameter_row.try_get("", "request_parameters")?;
    assert_eq!(parameters["chat"]["temperature"]["max"].as_f64(), Some(2.0));
    assert_eq!(parameters["chat"]["n"]["max"].as_f64(), Some(10.0));

    let embedding = database
        .query_one(
            &Query::select()
                .column(Alias::new("max_input_tokens"))
                .from(Alias::new("model_capabilities"))
                .join(
                    JoinType::InnerJoin,
                    Alias::new("catalog_models"),
                    Expr::col((Alias::new("model_capabilities"), Alias::new("model_id")))
                        .equals((Alias::new("catalog_models"), Alias::new("id"))),
                )
                .and_where(Expr::col(Alias::new("namespace")).eq("openai"))
                .and_where(Expr::col(Alias::new("resource_key")).eq("text-embedding-3-large"))
                .and_where(
                    Expr::col(Alias::new("capability"))
                        .cast_as(Alias::new("text"))
                        .eq("embedding"),
                )
                .to_owned(),
        )
        .await?
        .unwrap();
    assert_eq!(embedding.try_get::<i64>("", "max_input_tokens")?, 8191);
    let reasoning = database
        .query_one(
            &Query::select()
                .columns([
                    Alias::new("max_thinking_tokens"),
                    Alias::new("configuration"),
                ])
                .from(Alias::new("model_capabilities"))
                .and_where(Expr::col(Alias::new("max_thinking_tokens")).eq(24576))
                .limit(1)
                .to_owned(),
        )
        .await?
        .unwrap();
    let configuration: serde_json::Value = reasoning.try_get("", "configuration")?;
    assert!(configuration.get("maxThinkingTokenBudget").is_none());
    assert!(configuration.get("minBudgetTokens").is_none());

    let snapshots = database
        .query_all(
            &Query::select()
                .column(Alias::new("namespace"))
                .column(Alias::new("definition"))
                .column(Alias::new("context_window"))
                .from(Alias::new("catalog_models"))
                .join(
                    JoinType::InnerJoin,
                    Alias::new("model_capabilities"),
                    Expr::col((Alias::new("model_capabilities"), Alias::new("model_id")))
                        .equals((Alias::new("catalog_models"), Alias::new("id"))),
                )
                .and_where(
                    Expr::col(Alias::new("capability"))
                        .cast_as(Alias::new("text"))
                        .eq("text"),
                )
                .and_where(Expr::col(Alias::new("namespace")).is_in(["openai", "azure"]))
                .and_where(Expr::col(Alias::new("resource_key")).eq("gpt-4o-2024-11-20"))
                .and_where(
                    Expr::col(Alias::new("use_id")).in_subquery(
                        Query::select()
                            .column(Alias::new("id"))
                            .from(Alias::new("catalog_models"))
                            .and_where(Expr::col(Alias::new("namespace")).eq("base-models"))
                            .and_where(Expr::col(Alias::new("price_book_id")).is_not_null())
                            .and_where(
                                Expr::col(Alias::new("resource_key"))
                                    .eq("openai-gpt-4o-2024-11-20"),
                            )
                            .to_owned(),
                    ),
                )
                .to_owned(),
        )
        .await?;
    assert_eq!(snapshots.len(), 2);
    for snapshot in snapshots {
        let namespace: String = snapshot.try_get("", "namespace")?;
        let local: serde_json::Value = snapshot.try_get("", "definition")?;
        assert_eq!(
            local["set"]["provider"],
            format!("{namespace}/{namespace}@1")
        );
        assert_eq!(local["set"]["model"], "gpt-4o-2024-11-20");
        if namespace == "openai" {
            assert_eq!(snapshot.try_get::<i64>("", "context_window")?, 128_000);
        }
    }

    let source = database
        .query_one(
            &Query::select()
                .column(Alias::new("details"))
                .from(Alias::new("catalog_sources"))
                .and_where(Expr::col(Alias::new("name")).eq("lite"))
                .to_owned(),
        )
        .await?
        .expect("shared catalog source");
    assert_eq!(
        source.try_get::<serde_json::Value>("", "details")?,
        serde_json::json!({"references": [{"code": "lite", "id": ""}]}),
    );
    let root = DbContext::new(Arc::new(PostgresConnection::new(database)));
    root.scope(async {
        let catalog = CatalogRepository;
        let order_by_name = || {
            vec![compallm_query::OrderBy {
                field: "name".into(),
                direction: compallm_query::OrderByDirection::AscNullsLast,
            }]
        };
        let first = catalog
            .list(
                Box::new(CatalogQuery::default()),
                Pagination {
                    first: Some(4),
                    ..Default::default()
                },
                order_by_name(),
                "baseline-test",
                None,
            )
            .await?;
        assert!(first.page_info.has_next_page);
        let second = catalog
            .list(
                Box::new(CatalogQuery::default()),
                Pagination {
                    first: Some(4),
                    after: first
                        .edges
                        .last()
                        .map(|edge| compallm_query::Cursor(edge.cursor.clone())),
                    ..Default::default()
                },
                order_by_name(),
                "baseline-test",
                None,
            )
            .await?;
        assert_eq!(
            first
                .edges
                .iter()
                .chain(&second.edges)
                .map(|edge| &edge.node.id)
                .collect::<BTreeSet<_>>()
                .len(),
            8
        );
        assert!(second.page_info.has_previous_page);
        assert!(first.edges.last().unwrap().node.name <= second.edges.first().unwrap().node.name);
        let openai = catalog.model("openai", "gpt-4o", None).await?.unwrap();
        assert_eq!(openai.name, "gpt-4o");
        assert_eq!(openai.limits.context_tokens, Some(128_000));
        let provider = catalog.provider("openai").await?.unwrap();
        assert_eq!(
            provider.config_url.as_deref(),
            Some("https://api.openai.com/v1/models")
        );
        assert!(
            catalog
                .provider("azure")
                .await?
                .unwrap()
                .config_url
                .is_none()
        );
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    Ok(())
}

async fn seed_counts(db: &sea_orm::DatabaseConnection) -> anyhow::Result<[i64; 4]> {
    let mut counts = [0; 4];
    for (index, table) in [
        "catalog_providers",
        "catalog_models",
        "catalog_models",
        "rules",
    ]
    .into_iter()
    .enumerate()
    {
        let mut query = Query::select();
        query
            .expr_as(Expr::col(Asterisk).count(), Alias::new("count"))
            .from(Alias::new(table));
        match index {
            2 => {
                query.and_where(Expr::col(Alias::new("listed")).eq(true));
            }
            3 => {
                let models = Query::select()
                    .column(Alias::new("id"))
                    .from(Alias::new("catalog_models"))
                    .and_where(Expr::col(Alias::new("organization_id")).is_null())
                    .to_owned();
                query.and_where(Expr::col(Alias::new("catalog_model_id")).in_subquery(models));
            }
            _ => {}
        }
        if index != 3 {
            query.and_where(Expr::col(Alias::new("organization_id")).is_null());
        }
        counts[index] = db
            .query_one(&query.to_owned())
            .await?
            .unwrap()
            .try_get("", "count")?;
    }
    Ok(counts)
}

async fn seeded_provider_logos(
    db: &sea_orm::DatabaseConnection,
) -> anyhow::Result<BTreeSet<(String, String)>> {
    let rows = db
        .query_all(
            &Query::select()
                .columns([Alias::new("resource_key"), Alias::new("logo_url")])
                .from(Alias::new("catalog_providers"))
                .and_where(Expr::col(Alias::new("organization_id")).is_null())
                .to_owned(),
        )
        .await?;
    let portal = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../portal/static");
    rows.into_iter()
        .map(|row| {
            let provider: String = row.try_get("", "resource_key")?;
            let logo: String = row.try_get("", "logo_url")?;
            let filename = logo
                .strip_prefix("/assets/providers/")
                .filter(|filename| !filename.contains('/'))
                .ok_or_else(|| anyhow::anyhow!("expected bundled artwork for {provider}"))?;
            anyhow::ensure!(
                portal.join("assets/providers").join(filename).is_file(),
                "missing artwork for {provider}: {logo}"
            );
            Ok((provider, logo))
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires CATALOG_BASELINE_TEST_URL with migrations and the development workspace fixture"]
async fn logical_model_edits_keep_the_same_identity_and_update_routes() -> anyhow::Result<()> {
    compallm_postgres::init_id_generator("catalog-baseline")?;
    let database = Arc::new(Database::connect(std::env::var("CATALOG_BASELINE_TEST_URL")?).await?);
    let organization = database
        .query_one(
            &Query::select()
                .column(Alias::new("id"))
                .from(Alias::new("organizations"))
                .limit(1)
                .to_owned(),
        )
        .await?
        .unwrap();
    let organization = u64::try_from(organization.try_get::<i64>("", "id")?)?;
    let root = DbContext::new(Arc::new(PostgresConnection::new(database)));
    root.scope(async {
        let names = format!("model-{}", compallm_postgres::next_id().await?);
        let catalog = CatalogRepository;
        let template = catalog.provider("openai").await?.unwrap();
        let definition = catalog.model("openai", "gpt-4o", None).await?.unwrap();
        let cipher =
            ProviderCredentialCipher::new("disposable-catalog-baseline-credential-secret")?;
        let credential = ProviderApiKey::new("test-provider-key", &cipher)?;
        let mut provider =
            IntegratedProvider::new(organization, names.clone(), template.connection, credential);
        provider.set_catalog_origin(Some(template.revision_id));
        provider.initialize_id().await?;
        let mut model = IntegratedModel::try_from((&definition, Protocol::Openai))?;
        model.initialize_id(&provider).await?;
        let installations = IntegratedProviderRepository;
        let saved = installations.insert(provider, &[model]).await?;
        let installed = Arc::new(installations.find_by_id(saved.id()).await?.unwrap());
        let models = installations.models(&installed).await?;
        let target = Arc::new(models.into_iter().next().unwrap());
        let target_id = target.id();
        let config = FacingModelConfiguration::new(names);
        let route = Route::new(std::num::NonZeroU64::MIN, "primary".into(), Some(0), None,
            Arc::clone(&installed), Arc::clone(&target)).unwrap();
        let backup = Route::new(2_u64.try_into()?, "backup".into(), Some(1), None,
            Arc::clone(&installed), target).unwrap();
        let mut model = FacingModel::new(organization, config.clone());
        model.initialize_id().await?;
        let mut routing = Router::new(model.router_id().unwrap(), organization, vec![route, backup]).unwrap();
        routing.selection_strategy = Some(SelectionStrategy::Ordered);
        routing.retry.errors = vec![RetryError::RateLimited];
        routing.retry.max_attempts = Some(3);
        routing.retry.retries_per_target = Some(1);
        routing.retry.timeout_ms = Some(5000);
        routing.retry.after_response_started = Some(RetryAfterResponseStarted::Never);
        let repository = FacingModelRepository;
        let first = repository.insert(model, &routing).await?;
        let first_router_id = first.router_id().unwrap();
        let first_route_id = RouterRepository
            .find_by_id(organization, first_router_id)
            .await?
            .unwrap()
            .routes()[0]
            .id();
        let resource_id = first.id().unwrap();
        let mut revised = config;
        revised.name.push_str("-revised");
        let next = repository
            .update(FacingModel::from_id(organization, resource_id, revised.clone()))
            .await?;
        assert_eq!(next.id(), Some(resource_id));
        assert_eq!(next.router_id(), first.router_id());
        assert_eq!(next.configuration(), &revised);
        let router = RouterRepository.find_by_id(organization, next.router_id().unwrap()).await?.unwrap();
        assert_eq!(router.selection_strategy, routing.selection_strategy);
        assert_eq!(router.retry, routing.retry);
        assert_eq!(router.routes()[0].id(), first_route_id);
        assert_eq!(router.integrated_models().next().unwrap().id(), target_id);
        let mut edited = installations.model(&installed, target_id).await?.unwrap();
        edited.catalog_mut().name = "revised-upstream".into();
        let edited = installations.update_model(edited, &["name".into()]).await?;
        assert_eq!(edited.id(), target_id);
        let routed = RouterRepository.find_by_id(organization, next.router_id().unwrap()).await?.unwrap();
        assert_eq!(routed.integrated_models().next().unwrap().catalog().name, "revised-upstream");
        assert!(matches!(installations.set_model_enabled(saved.id(), target_id, false).await,
            Err(compallm_core::persistent::integrated_provider::IntegratedProviderRepositoryError::RoutesInUse)));
        assert!(matches!(installations.remove_model(saved.id(), target_id).await,
            Err(compallm_core::persistent::integrated_provider::IntegratedProviderRepositoryError::RoutesInUse)));
        assert!(matches!(installations.delete(organization, saved.id()).await,
            Err(compallm_core::persistent::integrated_provider::IntegratedProviderRepositoryError::RoutesInUse)));
        let router_id = next.router_id().unwrap();
        let updated = repository
            .remove_route(organization, resource_id.get(), router_id, first_route_id)
            .await?;
        assert_eq!(updated.router_id(), Some(router_id));
        assert_eq!(updated.id(), Some(resource_id));
        assert_eq!(updated.configuration(), &revised);
        let remaining = RouterRepository.find_by_id(organization, router_id).await?.unwrap();
        assert_eq!(remaining.routes().len(), 1);
        assert_eq!(remaining.routes()[0].id(), router.routes()[1].id());
        repository.remove_route(organization, resource_id.get(), router_id, remaining.routes()[0].id()).await?;
        assert!(installations.remove_model(saved.id(), target_id).await?);
        installations.delete(organization, saved.id()).await?;
        let disabled = repository.delete(organization, resource_id.get()).await?;
        assert!(!disabled.configuration().enabled);
        assert_eq!(disabled.id(), Some(resource_id));
        assert_eq!(disabled.router_id(), Some(router_id));
        Ok::<_, anyhow::Error>(())
    })
    .await
}

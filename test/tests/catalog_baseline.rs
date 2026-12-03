use std::collections::BTreeSet;

use compallm_core::{
    model::{Model, ModelConfiguration, ModelRevision, ModelTarget},
    persistent::{DbContext, model::ModelRepository as _, provider::ProviderRepository as _},
    provider::{Protocol, Provider, ProviderApiKey, ProviderCredentialCipher, ProviderModel},
};
use compallm_postgres::{
    Migrator,
    catalog::repository::CatalogRepository,
    postgres_connection::PostgresConnection,
    repository::{model::ModelRepository, provider::ProviderRepository},
};
use compallm_query::{Pagination, Query as CatalogQuery};
use sea_orm::{
    ConnectionTrait, Database, ExprTrait,
    sea_query::{Alias, Asterisk, Expr, Query},
};
use sea_orm_migration::MigratorTrait;
use std::sync::Arc;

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

    let snapshots = database
        .query_all(
            &Query::select()
                .column(Alias::new("namespace"))
                .column(Alias::new("definition"))
                .column(Alias::new("context_window"))
                .from(Alias::new("catalog_models"))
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
        let first = catalog
            .list(
                Box::new(CatalogQuery::default()),
                Pagination {
                    first: Some(4),
                    ..Default::default()
                },
                Vec::new(),
                "baseline-test",
                None,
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
                Vec::new(),
                "baseline-test",
                None,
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

#[tokio::test]
#[ignore = "requires CATALOG_BASELINE_TEST_URL with migrations and the development workspace fixture"]
async fn logical_model_edits_publish_revisions_and_reject_stale_writes() -> anyhow::Result<()> {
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
            Provider::new(organization, names.clone(), template.connection, credential);
        provider.set_catalog_origin(Some(template.revision_id));
        provider
            .models
            .push(ProviderModel::try_from((&definition, Protocol::Openai))?);
        provider.initialize_ids().await?;
        let installations = ProviderRepository;
        let saved = installations.insert(provider).await?;
        let installed = installations.find_by_id(saved.id()).await?.unwrap();
        let target = &installed.models[0];
        let mut config = ModelConfiguration::new(names);
        config.targets.push(ModelTarget {
            name: "primary".into(),
            provider_id: saved.id(),
            installed_model_id: target.id(),
            installed: true,
            model_catalog_id: target.template.as_ref().unwrap().revision_id.unwrap(),
            priority: Some(0),
            weight: None,
            enabled: true,
        });
        let mut model = Model::new(organization, config.clone());
        model.initialize_id().await?;
        let repository = ModelRepository;
        let first = repository.insert(model).await?;
        let ModelRevision {
            resource_id,
            row_id,
            ..
        } = first.revision().unwrap();
        let mut revised = config;
        revised.name.push_str("-revised");
        let next = repository
            .update(Model::from_revision(
                organization,
                first.revision().unwrap(),
                revised,
            ))
            .await?;
        let identity = next.revision().unwrap();
        assert_eq!(identity.resource_id, resource_id);
        assert_ne!(identity.row_id, row_id);
        assert_eq!(identity.revision.get(), 2);
        assert!(matches!(
            repository.update(first).await,
            Err(compallm_core::persistent::model::ModelRepositoryError::RevisionConflict)
        ));
        installations.delete(organization, saved.id()).await?;
        let disabled = repository.delete(organization, resource_id.get()).await?;
        assert!(!disabled.configuration().enabled);
        assert!(!disabled.configuration().targets[0].installed);
        assert_eq!(
            disabled.configuration().targets[0].installed_model_id,
            target.id()
        );
        assert_eq!(disabled.revision().unwrap().revision.get(), 3);
        Ok::<_, anyhow::Error>(())
    })
    .await
}

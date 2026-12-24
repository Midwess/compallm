use compallm_postgres::{Migrator, repository::route_health::RouteHealth};
use sea_orm::{ConnectionTrait, Database, TransactionTrait};
use sea_orm_migration::{MigratorTrait, SchemaManager};

#[tokio::test]
#[ignore = "requires ROUTE_HEALTH_TEST_URL for an empty, disposable PostgreSQL database"]
async fn expired_cooldown_allows_one_probe_and_rejects_stale_results() -> anyhow::Result<()> {
    let db = Database::connect(std::env::var("ROUTE_HEALTH_TEST_URL")?).await?;
    let schema = SchemaManager::new(&db);
    anyhow::ensure!(!schema.has_table("router_routes").await?);
    db.execute_unprepared(
        "CREATE TABLE public.router_routes (id bigint PRIMARY KEY, router_id bigint NOT NULL,
            priority integer);
         CREATE INDEX router_routes_order_idx ON public.router_routes (router_id, priority, id);
         INSERT INTO public.router_routes VALUES (1, 1, NULL);",
    )
    .await?;
    let migration = Migrator::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261223_000001_add_router_route_unavailable")
        .unwrap();
    migration.up(&schema).await?;

    let route = RouteHealth::new(1, 1);
    assert!(route.claim(&db).await?.is_none());
    route.record_failure(&db).await?;
    assert!(route.claim(&db).await?.is_none());
    let row = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Postgres,
            "SELECT unavailable - CURRENT_TIMESTAMP BETWEEN interval '119 seconds'
                AND interval '120 seconds' AS cooling FROM public.router_routes",
        ))
        .await?
        .unwrap();
    assert!(row.try_get::<bool>("", "cooling")?);
    db.execute_unprepared("UPDATE public.router_routes SET unavailable = CURRENT_TIMESTAMP")
        .await?;

    let transaction = db.begin().await?;
    transaction
        .execute_unprepared("SELECT id FROM public.router_routes FOR UPDATE")
        .await?;
    assert!(route.claim(&db).await?.is_none());
    transaction.rollback().await?;

    let (first, second) = tokio::try_join!(route.claim(&db), route.claim(&db))?;
    assert_ne!(first.is_some(), second.is_some());
    let stale = first.or(second).unwrap();
    db.execute_unprepared("UPDATE public.router_routes SET probe_until = CURRENT_TIMESTAMP")
        .await?;
    let owner = route.claim(&db).await?.unwrap();
    stale.record_success(&db).await?;
    stale.record_failure(&db).await?;
    assert!(route.claim(&db).await?.is_none());
    owner.record_success(&db).await?;
    let row = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Postgres,
            "SELECT unavailable IS NULL AND probe_until IS NULL AND probe_token IS NULL
                AS healthy FROM public.router_routes",
        ))
        .await?
        .unwrap();
    assert!(row.try_get::<bool>("", "healthy")?);
    migration.down(&schema).await?;
    Ok(())
}

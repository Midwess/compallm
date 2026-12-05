use sea_orm_migration::{prelude::*, sea_query::extension::postgres::Type};

mod indexes;
mod predefined;
mod tables;
mod types;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let catalog = compallm_core::catalog::Catalog::from_public_sources(
            predefined::BUNDLES.iter().copied(),
        )
        .map_err(|error| DbErr::Custom(format!("{error:#}")))?;
        let seed = crate::catalog::seed::CatalogSeed::try_from((catalog, predefined::SOURCE))?;

        for (name, values) in types::TYPES {
            manager
                .create_type(
                    Type::create()
                        .as_enum(Alias::new(*name))
                        .values(values.iter().map(|value| Alias::new(*value)))
                        .to_owned(),
                )
                .await?;
        }

        let db = manager.get_connection();
        db.execute_unprepared(
            "CREATE SEQUENCE public.catalog_row_id_seq AS bigint START WITH 2000000000",
        )
        .await?;
        for table in tables::tables() {
            manager.create_table(table).await?;
        }
        seed.insert(db).await?;

        for table in ["catalog_providers", "catalog_models"] {
            manager
                .create_foreign_key(
                    ForeignKey::create()
                        .name(format!("{table}_use"))
                        .from(Alias::new(table), Alias::new("use_id"))
                        .to(Alias::new(table), Alias::new("id"))
                        .on_delete(ForeignKeyAction::Restrict)
                        .to_owned(),
                )
                .await?;
        }
        indexes::create(manager).await?;
        db.execute_unprepared(include_str!(
            "m20261205_000001_create_catalog/router_constraints.sql"
        ))
        .await?;
        db.execute_unprepared(include_str!(
            "m20261205_000001_create_catalog/integrity.sql"
        ))
        .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE public.facing_models DROP CONSTRAINT facing_models_router_owner",
            )
            .await?;
        for name in [
            "router_routes",
            "default_sources",
            "rules",
            "routers",
            "facing_models",
            "integrated_models",
            "integrated_providers",
            "model_capabilities",
            "catalog_models",
            "catalog_providers",
            "price_rates",
            "price_books",
            "catalog_sources",
        ] {
            manager
                .drop_table(Table::drop().table(Alias::new(name)).to_owned())
                .await?;
        }
        manager
            .get_connection()
            .execute_unprepared(include_str!(
                "m20261205_000001_create_catalog/integrity_down.sql"
            ))
            .await?;
        for (name, _) in types::TYPES.iter().rev() {
            manager
                .drop_type(Type::drop().name(Alias::new(*name)).to_owned())
                .await?;
        }
        Ok(())
    }
}

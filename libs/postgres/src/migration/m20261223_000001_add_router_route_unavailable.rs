use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table((Alias::new("public"), Alias::new("router_routes")))
                    .add_column(
                        ColumnDef::new(Alias::new("unavailable")).timestamp_with_time_zone(),
                    )
                    .add_column(
                        ColumnDef::new(Alias::new("probe_until")).timestamp_with_time_zone(),
                    )
                    .add_column(ColumnDef::new(Alias::new("probe_token")).uuid())
                    .to_owned(),
            )
            .await?;
        manager
            .drop_index(
                Index::drop()
                    .name("router_routes_order_idx")
                    .table((Alias::new("public"), Alias::new("router_routes")))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("router_routes_router_priority_unique")
                    .table((Alias::new("public"), Alias::new("router_routes")))
                    .col(Alias::new("router_id"))
                    .col(Alias::new("priority"))
                    .unique()
                    .nulls_not_distinct()
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .name("router_routes_router_priority_unique")
                    .table((Alias::new("public"), Alias::new("router_routes")))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("router_routes_order_idx")
                    .table((Alias::new("public"), Alias::new("router_routes")))
                    .col(Alias::new("router_id"))
                    .col(Alias::new("priority"))
                    .col(Alias::new("id"))
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table((Alias::new("public"), Alias::new("router_routes")))
                    .drop_column(Alias::new("unavailable"))
                    .drop_column(Alias::new("probe_token"))
                    .drop_column(Alias::new("probe_until"))
                    .to_owned(),
            )
            .await
    }
}

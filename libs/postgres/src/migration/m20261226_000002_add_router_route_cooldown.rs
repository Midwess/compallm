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
                        ColumnDef::new(Alias::new("unavailable_until")).timestamp_with_time_zone(),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table((Alias::new("public"), Alias::new("router_routes")))
                    .drop_column(Alias::new("unavailable_until"))
                    .to_owned(),
            )
            .await
    }
}

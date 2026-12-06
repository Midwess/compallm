use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("m20261114_000036_user_row_security/up.sql"))
            .await?;
        manager
            .get_connection()
            .execute_unprepared(include_str!(
                "m20261114_000036_user_row_security/catalog.sql"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!(
                "m20261114_000036_user_row_security/catalog_down.sql"
            ))
            .await?;
        manager
            .get_connection()
            .execute_unprepared(include_str!("m20261114_000036_user_row_security/down.sql"))
            .await?;
        Ok(())
    }
}

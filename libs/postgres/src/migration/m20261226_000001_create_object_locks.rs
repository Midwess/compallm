use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .if_not_exists()
                    .table(ObjectLocks::Table)
                    .col(ColumnDef::new(ObjectLocks::Id).big_integer().not_null())
                    .col(ColumnDef::new(ObjectLocks::TableName).text().not_null())
                    .col(
                        ColumnDef::new(ObjectLocks::RecordId)
                            .big_integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(ObjectLocks::ReleasedAt)
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(
                        Index::create()
                            .name("object_locks_pkey")
                            .col(ObjectLocks::TableName)
                            .col(ObjectLocks::RecordId),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(ObjectLocks::Table).to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum ObjectLocks {
    Table,
    Id,
    #[sea_orm(iden = "table")]
    TableName,
    RecordId,
    ReleasedAt,
}

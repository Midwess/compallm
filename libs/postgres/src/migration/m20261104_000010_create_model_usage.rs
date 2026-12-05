use sea_orm_migration::{
    prelude::*,
    sea_query::{IndexCreateStatement, TableCreateStatement},
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.create_table(facing_model_usage_table()).await?;
        for index in facing_model_usage_indexes() {
            manager.create_index(index).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(FacingModelUsage::Table).to_owned())
            .await
    }
}

fn facing_model_usage_table() -> TableCreateStatement {
    Table::create()
        .table(FacingModelUsage::Table)
        .col(
            ColumnDef::new(FacingModelUsage::Id)
                .big_integer()
                .not_null()
                .primary_key(),
        )
        .col(
            ColumnDef::new(FacingModelUsage::OrganizationId)
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new(FacingModelUsage::UserId)
                .big_integer()
                .null(),
        )
        .col(
            ColumnDef::new(FacingModelUsage::ApiKeyId)
                .big_integer()
                .null(),
        )
        .col(
            ColumnDef::new(FacingModelUsage::FacingModelRevisionId)
                .big_integer()
                .null(),
        )
        .check(Expr::col(FacingModelUsage::Id).gt(0))
        .foreign_key(
            ForeignKey::create()
                .name("facing_model_usage_organization_fkey")
                .from(FacingModelUsage::Table, FacingModelUsage::OrganizationId)
                .to(Organizations::Table, Organizations::Id)
                .on_delete(ForeignKeyAction::Restrict)
                .on_update(ForeignKeyAction::NoAction),
        )
        .foreign_key(
            ForeignKey::create()
                .name("facing_model_usage_user_fkey")
                .from(FacingModelUsage::Table, FacingModelUsage::UserId)
                .to(Users::Table, Users::Id)
                .on_delete(ForeignKeyAction::Restrict)
                .on_update(ForeignKeyAction::NoAction),
        )
        .foreign_key(
            ForeignKey::create()
                .name("facing_model_usage_membership_fkey")
                .from(
                    FacingModelUsage::Table,
                    (FacingModelUsage::OrganizationId, FacingModelUsage::UserId),
                )
                .to(
                    OrganizationMembers::Table,
                    (
                        OrganizationMembers::OrganizationId,
                        OrganizationMembers::UserId,
                    ),
                )
                .on_delete(ForeignKeyAction::Restrict)
                .on_update(ForeignKeyAction::NoAction),
        )
        .foreign_key(
            ForeignKey::create()
                .name("facing_model_usage_api_key_scope_fkey")
                .from(
                    FacingModelUsage::Table,
                    (FacingModelUsage::OrganizationId, FacingModelUsage::ApiKeyId),
                )
                .to(ApiKeys::Table, (ApiKeys::OrganizationId, ApiKeys::Id))
                .on_delete(ForeignKeyAction::Restrict)
                .on_update(ForeignKeyAction::NoAction),
        )
        .foreign_key(
            ForeignKey::create()
                .name("facing_model_usage_api_key_owner_fkey")
                .from(
                    FacingModelUsage::Table,
                    (
                        FacingModelUsage::OrganizationId,
                        FacingModelUsage::UserId,
                        FacingModelUsage::ApiKeyId,
                    ),
                )
                .to(
                    ApiKeys::Table,
                    (ApiKeys::OrganizationId, ApiKeys::UserId, ApiKeys::Id),
                )
                .on_delete(ForeignKeyAction::Restrict)
                .on_update(ForeignKeyAction::NoAction),
        )
        .foreign_key(
            ForeignKey::create()
                .name("facing_model_usage_model_scope_fkey")
                .from(
                    FacingModelUsage::Table,
                    (
                        FacingModelUsage::OrganizationId,
                        FacingModelUsage::FacingModelRevisionId,
                    ),
                )
                .to(
                    FacingModels::Table,
                    (FacingModels::OrganizationId, FacingModels::Id),
                )
                .on_delete(ForeignKeyAction::Restrict)
                .on_update(ForeignKeyAction::NoAction),
        )
        .to_owned()
}

fn facing_model_usage_indexes() -> [IndexCreateStatement; 4] {
    [
        Index::create()
            .name("facing_model_usage_organization_id_id_unique")
            .table(FacingModelUsage::Table)
            .col(FacingModelUsage::OrganizationId)
            .col(FacingModelUsage::Id)
            .unique()
            .to_owned(),
        Index::create()
            .name("facing_model_usage_organization_user_id_unique")
            .table(FacingModelUsage::Table)
            .col(FacingModelUsage::OrganizationId)
            .col(FacingModelUsage::UserId)
            .col(FacingModelUsage::Id)
            .unique()
            .to_owned(),
        Index::create()
            .name("facing_model_usage_organization_api_key_idx")
            .table(FacingModelUsage::Table)
            .col(FacingModelUsage::OrganizationId)
            .col(FacingModelUsage::ApiKeyId)
            .to_owned(),
        Index::create()
            .name("facing_model_usage_organization_model_idx")
            .table(FacingModelUsage::Table)
            .col(FacingModelUsage::OrganizationId)
            .col(FacingModelUsage::FacingModelRevisionId)
            .to_owned(),
    ]
}

#[derive(DeriveIden)]
enum FacingModelUsage {
    Table,
    Id,
    OrganizationId,
    UserId,
    ApiKeyId,
    FacingModelRevisionId,
}
#[derive(DeriveIden)]
enum Organizations {
    Table,
    Id,
}
#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}
#[derive(DeriveIden)]
enum OrganizationMembers {
    Table,
    OrganizationId,
    UserId,
}
#[derive(DeriveIden)]
enum ApiKeys {
    Table,
    OrganizationId,
    UserId,
    Id,
}
#[derive(DeriveIden)]
enum FacingModels {
    Table,
    OrganizationId,
    Id,
}

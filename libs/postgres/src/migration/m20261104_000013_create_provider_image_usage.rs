use sea_orm_migration::{
    prelude::*,
    sea_query::{IndexCreateStatement, TableCreateStatement},
};
use serde_json::json;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.create_table(provider_image_usage_table()).await?;
        for index in provider_image_usage_indexes() {
            manager.create_index(index).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(ProviderImageUsage::Table).to_owned())
            .await
    }
}

fn provider_image_usage_table() -> TableCreateStatement {
    Table::create()
        .table(ProviderImageUsage::Table)
        .col(
            ColumnDef::new(ProviderImageUsage::Id)
                .big_integer()
                .not_null()
                .primary_key(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::OrganizationId)
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::FacingModelUsageId)
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::AttemptId)
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::RouterRouteId)
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::IntegratedModelId)
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::IntegratedProviderId)
                .big_integer()
                .not_null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::ProviderRequestId)
                .text()
                .null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::Status)
                .custom(ProviderUsageStatus::Enum)
                .not_null()
                .default("in_progress"),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::UsdPerImage)
                .decimal_len(20, 8)
                .null()
                .check(Expr::col(ProviderImageUsage::UsdPerImage).gte(0)),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::ImageCount)
                .big_integer()
                .null(),
        )
        .col(
            ColumnDef::new(ProviderImageUsage::Conditions)
                .json_binary()
                .not_null()
                .default(json!({}))
                .check(
                    Func::cust(Alias::new("jsonb_typeof"))
                        .arg(Expr::col(ProviderImageUsage::Conditions))
                        .eq("object"),
                ),
        )
        .check(Expr::col(ProviderImageUsage::Id).gt(0))
        .check(Expr::col(ProviderImageUsage::AttemptId).gt(0))
        .check(Expr::col(ProviderImageUsage::ImageCount).gte(0))
        .foreign_key(
            ForeignKey::create()
                .name("provider_image_usage_facing_model_usage_scope_fkey")
                .from(
                    ProviderImageUsage::Table,
                    (
                        ProviderImageUsage::OrganizationId,
                        ProviderImageUsage::FacingModelUsageId,
                    ),
                )
                .to(
                    FacingModelUsage::Table,
                    (FacingModelUsage::OrganizationId, FacingModelUsage::Id),
                )
                .on_delete(ForeignKeyAction::Cascade)
                .on_update(ForeignKeyAction::NoAction),
        )
        .to_owned()
}

fn provider_image_usage_indexes() -> [IndexCreateStatement; 5] {
    [
        Index::create()
            .name("provider_image_usage_attempt_idx")
            .table(ProviderImageUsage::Table)
            .col(ProviderImageUsage::OrganizationId)
            .col(ProviderImageUsage::AttemptId)
            .to_owned(),
        Index::create()
            .name("provider_image_usage_facing_model_usage_idx")
            .table(ProviderImageUsage::Table)
            .col(ProviderImageUsage::OrganizationId)
            .col(ProviderImageUsage::FacingModelUsageId)
            .to_owned(),
        Index::create()
            .name("provider_image_usage_integrated_model_idx")
            .table(ProviderImageUsage::Table)
            .col(ProviderImageUsage::OrganizationId)
            .col(ProviderImageUsage::IntegratedModelId)
            .to_owned(),
        Index::create()
            .name("provider_image_usage_route_idx")
            .table(ProviderImageUsage::Table)
            .col(ProviderImageUsage::OrganizationId)
            .col(ProviderImageUsage::RouterRouteId)
            .to_owned(),
        Index::create()
            .name("provider_image_usage_request_idx")
            .table(ProviderImageUsage::Table)
            .col(ProviderImageUsage::OrganizationId)
            .col(ProviderImageUsage::IntegratedProviderId)
            .col(ProviderImageUsage::ProviderRequestId)
            .to_owned(),
    ]
}

#[derive(DeriveIden)]
enum ProviderUsageStatus {
    #[sea_orm(iden = "provider_usage_status")]
    Enum,
}
#[derive(DeriveIden)]
enum ProviderImageUsage {
    Table,
    Id,
    OrganizationId,
    FacingModelUsageId,
    AttemptId,
    RouterRouteId,
    IntegratedModelId,
    IntegratedProviderId,
    ProviderRequestId,
    Status,
    UsdPerImage,
    ImageCount,
    Conditions,
}
#[derive(DeriveIden)]
enum FacingModelUsage {
    Table,
    OrganizationId,
    Id,
}

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Inline the same parent visibility checks so PostgreSQL can plan them together.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER POLICY catalog_read ON public.rules USING (
                     EXISTS (SELECT 1 FROM public.catalog_providers WHERE id = rules.catalog_provider_id)
                     OR EXISTS (SELECT 1 FROM public.catalog_models WHERE id = rules.catalog_model_id)
                     OR EXISTS (SELECT 1 FROM public.facing_models WHERE id = rules.facing_model_revision_id));
                 ALTER POLICY catalog_read ON public.default_sources USING (
                     EXISTS (SELECT 1 FROM public.catalog_providers WHERE id = default_sources.catalog_provider_id)
                     OR EXISTS (SELECT 1 FROM public.catalog_models WHERE id = default_sources.catalog_model_id)
                     OR EXISTS (SELECT 1 FROM public.facing_models WHERE id = default_sources.facing_model_revision_id)
                     OR EXISTS (SELECT 1 FROM public.price_books WHERE id = default_sources.price_book_id));",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER POLICY catalog_read ON public.rules USING (compallm_rls.catalog_child_visible(
                     catalog_provider_id, catalog_model_id, facing_model_revision_id, NULL));
                 ALTER POLICY catalog_read ON public.default_sources USING (compallm_rls.catalog_child_visible(
                     catalog_provider_id, catalog_model_id, facing_model_revision_id, price_book_id));",
            )
            .await?;
        Ok(())
    }
}

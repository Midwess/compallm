use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Uncorrelated subqueries let PostgreSQL cost the hashed parent sets before deciding to JIT.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER POLICY catalog_read ON public.model_capabilities USING (
                     model_id IN (SELECT id FROM public.catalog_models));
                 ALTER POLICY catalog_read ON public.price_rates USING (
                     price_book_id IN (SELECT id FROM public.price_books));
                 ALTER POLICY catalog_read ON public.rules USING (
                     catalog_provider_id IN (SELECT id FROM public.catalog_providers)
                     OR catalog_model_id IN (SELECT id FROM public.catalog_models)
                     OR facing_model_revision_id IN (SELECT id FROM public.facing_models));
                 ALTER POLICY catalog_read ON public.default_sources USING (
                     catalog_provider_id IN (SELECT id FROM public.catalog_providers)
                     OR catalog_model_id IN (SELECT id FROM public.catalog_models)
                     OR facing_model_revision_id IN (SELECT id FROM public.facing_models)
                     OR price_book_id IN (SELECT id FROM public.price_books));",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER POLICY catalog_read ON public.model_capabilities USING (
                     EXISTS (SELECT 1 FROM public.catalog_models WHERE id = model_capabilities.model_id));
                 ALTER POLICY catalog_read ON public.price_rates USING (
                     EXISTS (SELECT 1 FROM public.price_books WHERE id = price_rates.price_book_id));
                 ALTER POLICY catalog_read ON public.rules USING (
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
}

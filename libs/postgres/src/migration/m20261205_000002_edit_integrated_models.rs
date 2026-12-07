use sea_orm_migration::prelude::*;

const CHECK_REVISION: &str =
    "CREATE OR REPLACE FUNCTION public.restrict_routed_membership_changes() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF OLD.integrated_provider_id = NEW.integrated_provider_id AND EXISTS (
        SELECT 1 FROM public.catalog_models previous
        JOIN public.catalog_models next ON next.resource_id = previous.resource_id
            AND next.revision = previous.revision + 1 AND next.provider_id = previous.provider_id
        WHERE previous.id = OLD.model_catalog_id AND next.id = NEW.model_catalog_id
    ) THEN RETURN NEW; END IF;
    IF (OLD.integrated_provider_id, OLD.model_catalog_id) IS DISTINCT FROM
        (NEW.integrated_provider_id, NEW.model_catalog_id)
        AND EXISTS (SELECT 1 FROM public.router_routes WHERE integrated_model_id = OLD.id) THEN
        RAISE EXCEPTION 'remove or replace routes using this integration first'
            USING ERRCODE = '23503', CONSTRAINT = 'router_routes_integrated_model_fk';
    END IF;
    RETURN NEW;
END;
$$;";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "CREATE POLICY compallm_update ON public.integrated_models FOR UPDATE TO compallm_restricted
             USING (compallm_rls.allowed('provider.model.configuration.update', compallm_rls.entity(
                 'ProviderModel', id, (SELECT compallm_rls.organization_id()), true, integrated_provider_id))
                 OR compallm_rls.allowed('provider.model.pricing.update', compallm_rls.entity(
                 'ProviderModel', id, (SELECT compallm_rls.organization_id()), true, integrated_provider_id)));
             GRANT UPDATE (model_catalog_id) ON public.integrated_models TO compallm_restricted;",
        ).await?;
        manager
            .get_connection()
            .execute_unprepared(CHECK_REVISION)
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "REVOKE UPDATE (model_catalog_id) ON public.integrated_models FROM compallm_restricted;
             DROP POLICY compallm_update ON public.integrated_models;",
        ).await?;
        let baseline = include_str!("m20261205_000001_create_catalog/integrity.sql");
        let (_, function) = baseline
            .split_once("CREATE FUNCTION public.restrict_routed_membership_changes")
            .expect("baseline membership guard");
        let (function, _) = function
            .split_once("REVOKE ALL ON FUNCTION public.restrict_routed_membership_changes")
            .expect("baseline membership guard boundary");
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "CREATE OR REPLACE FUNCTION public.restrict_routed_membership_changes{function}"
            ))
            .await?;
        Ok(())
    }
}

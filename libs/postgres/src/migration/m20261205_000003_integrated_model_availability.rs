use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "ALTER TABLE public.integrated_models ADD COLUMN enabled boolean NOT NULL DEFAULT true;
             GRANT UPDATE (enabled) ON public.integrated_models TO compallm_restricted;
             ALTER POLICY compallm_update ON public.integrated_models
                 USING (compallm_rls.allowed('provider.model.configuration.update', compallm_rls.entity(
                     'ProviderModel', id, (SELECT compallm_rls.organization_id()), enabled, integrated_provider_id))
                     OR compallm_rls.allowed('provider.model.pricing.update', compallm_rls.entity(
                         'ProviderModel', id, (SELECT compallm_rls.organization_id()), enabled, integrated_provider_id)))
                 WITH CHECK (true);
             ALTER POLICY compallm_delete ON public.integrated_models
                 USING (compallm_rls.allowed('provider.model.delete', compallm_rls.entity(
                     'ProviderModel', id, (SELECT compallm_rls.organization_id()), enabled, integrated_provider_id)));
             CREATE FUNCTION public.check_integrated_model_availability() RETURNS trigger
             LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
             BEGIN
                 IF TG_TABLE_NAME = 'router_routes' THEN
                     PERFORM 1 FROM public.integrated_models
                     WHERE id = NEW.integrated_model_id AND enabled FOR SHARE;
                     IF NOT FOUND THEN RAISE EXCEPTION 'route requires an enabled integrated model' USING ERRCODE = '23514'; END IF;
                 ELSE
                     IF current_setting('role', true) = 'compallm_restricted' AND NOT compallm_rls.allowed(
                         'provider.model.configuration.update', compallm_rls.entity('ProviderModel', OLD.id,
                         compallm_rls.organization_id(), OLD.enabled, OLD.integrated_provider_id)) THEN
                         RAISE EXCEPTION 'availability permission denied' USING ERRCODE = '42501';
                     END IF;
                     IF NOT NEW.enabled AND EXISTS (SELECT 1 FROM public.router_routes WHERE integrated_model_id = OLD.id) THEN
                         RAISE EXCEPTION 'model has active routes' USING ERRCODE = '23503', CONSTRAINT = 'router_routes_integrated_model_fk';
                     END IF;
                 END IF;
                 RETURN NEW;
             END; $$;
             REVOKE ALL ON FUNCTION public.check_integrated_model_availability() FROM PUBLIC;
             CREATE TRIGGER check_integrated_model_enabled BEFORE INSERT ON public.router_routes
                 FOR EACH ROW EXECUTE FUNCTION public.check_integrated_model_availability();
             CREATE TRIGGER check_integrated_model_availability BEFORE UPDATE OF enabled ON public.integrated_models
                 FOR EACH ROW EXECUTE FUNCTION public.check_integrated_model_availability();",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TRIGGER check_integrated_model_enabled ON public.router_routes;
             DROP TRIGGER check_integrated_model_availability ON public.integrated_models;
             DROP FUNCTION public.check_integrated_model_availability();
             DROP POLICY compallm_update ON public.integrated_models;
             CREATE POLICY compallm_update ON public.integrated_models FOR UPDATE TO compallm_restricted
                 USING (compallm_rls.allowed('provider.model.configuration.update', compallm_rls.entity(
                     'ProviderModel', id, (SELECT compallm_rls.organization_id()), true, integrated_provider_id))
                     OR compallm_rls.allowed('provider.model.pricing.update', compallm_rls.entity(
                         'ProviderModel', id, (SELECT compallm_rls.organization_id()), true, integrated_provider_id)));
             ALTER POLICY compallm_delete ON public.integrated_models
                 USING (compallm_rls.allowed('provider.model.delete', compallm_rls.entity(
                     'ProviderModel', id, (SELECT compallm_rls.organization_id()), true, integrated_provider_id)));
             ALTER TABLE public.integrated_models DROP COLUMN enabled;",
            )
            .await?;
        Ok(())
    }
}

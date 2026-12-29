CREATE UNIQUE INDEX facing_models_organization_resource_unique
    ON public.facing_models (organization_id, resource_id);
CREATE UNIQUE INDEX facing_models_organization_name_unique
    ON public.facing_models (organization_id, name);

ALTER POLICY compallm_insert ON public.facing_models WITH CHECK (
    (SELECT compallm_rls.organization_allowed('model.create'))
);
DROP FUNCTION compallm_rls.publish_model(public.facing_models);

ALTER POLICY catalog_insert ON public.rules WITH CHECK (
    compallm_rls.catalog_child_write(catalog_provider_id, catalog_model_id, NULL)
);
ALTER POLICY catalog_insert ON public.default_sources WITH CHECK (
    compallm_rls.catalog_child_write(catalog_provider_id, catalog_model_id, price_book_id)
);
DROP FUNCTION compallm_rls.copy_model_rule(public.rules);
DROP FUNCTION compallm_rls.copy_model_source(public.default_sources);
DROP FUNCTION compallm_rls.copy_model_configuration(bigint);

CREATE OR REPLACE FUNCTION compallm_rls.publish_router(candidate public.routers) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.facing_models model
        WHERE model.id = candidate.facing_model_revision_id
            AND model.organization_id = candidate.organization_id
            AND model.organization_id = compallm_rls.organization_id()
            AND model.xmin = pg_current_xact_id_if_assigned()::xid
            AND (model.router_id = candidate.id OR EXISTS (
                SELECT 1 FROM public.rules rule
                WHERE rule.facing_model_revision_id = model.id AND rule.router_id = candidate.id
            ))
    );
$$;

CREATE OR REPLACE FUNCTION compallm_rls.router_can_publish(candidate_router bigint, candidate_org bigint)
RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.routers router
        JOIN public.facing_models model ON model.id = router.facing_model_revision_id
        WHERE router.id = candidate_router AND router.organization_id = candidate_org
            AND model.organization_id = compallm_rls.organization_id()
            AND (model.router_id = router.id OR EXISTS (
                SELECT 1 FROM public.rules rule
                WHERE rule.facing_model_revision_id = model.id AND rule.router_id = router.id
            ))
    );
$$;

DROP TRIGGER publish_router_routes ON public.facing_models;
CREATE OR REPLACE FUNCTION public.publish_router_routes() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM public.rules rule
        WHERE rule.facing_model_revision_id = NEW.id AND rule.router_id = NEW.router_id) THEN
        RAISE EXCEPTION 'the default router cannot also be a rule replacement' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE CONSTRAINT TRIGGER publish_router_routes AFTER INSERT ON public.facing_models
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.publish_router_routes();

CREATE POLICY compallm_update ON public.facing_models
    FOR UPDATE TO compallm_restricted USING (true) WITH CHECK (true);
GRANT UPDATE (name, enabled, model_catalog_id, price_book_id,
    unknown_cost_policy, estimated_cost_policy) ON public.facing_models TO compallm_restricted;

CREATE FUNCTION public.check_facing_model_update() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    resource jsonb;
    configuration_changed boolean;
    pricing_changed boolean;
    permitted boolean;
BEGIN
    IF current_setting('role', true) = 'compallm_restricted' THEN
        resource := compallm_rls.entity('Model', OLD.resource_id, OLD.organization_id, OLD.enabled);
        configuration_changed :=
            (OLD.name, OLD.enabled, OLD.model_catalog_id, OLD.unknown_cost_policy, OLD.estimated_cost_policy)
            IS DISTINCT FROM
            (NEW.name, NEW.enabled, NEW.model_catalog_id, NEW.unknown_cost_policy, NEW.estimated_cost_policy);
        pricing_changed := OLD.price_book_id IS DISTINCT FROM NEW.price_book_id;

        IF OLD.enabled AND NOT NEW.enabled AND NOT pricing_changed AND
            (OLD.name, OLD.model_catalog_id, OLD.unknown_cost_policy, OLD.estimated_cost_policy)
            IS NOT DISTINCT FROM
            (NEW.name, NEW.model_catalog_id, NEW.unknown_cost_policy, NEW.estimated_cost_policy) THEN
            permitted := compallm_rls.allowed('model.delete', resource);
        ELSE
            permitted := ((NOT configuration_changed AND pricing_changed)
                    OR compallm_rls.allowed('model.configuration.update', resource))
                AND (NOT pricing_changed OR compallm_rls.allowed('model.pricing.update', resource));
        END IF;
        IF NOT permitted THEN
            RAISE EXCEPTION 'facing model update denied' USING ERRCODE = '42501';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.check_facing_model_update() FROM PUBLIC;
CREATE TRIGGER check_facing_model_update BEFORE UPDATE ON public.facing_models
    FOR EACH ROW EXECUTE FUNCTION public.check_facing_model_update();

CREATE POLICY router_route_update ON public.router_routes FOR UPDATE TO compallm_restricted
    USING (compallm_rls.router_can_publish(router_id, (SELECT compallm_rls.organization_id())))
    WITH CHECK (compallm_rls.router_can_publish(router_id, (SELECT compallm_rls.organization_id())));
CREATE POLICY router_route_delete ON public.router_routes FOR DELETE TO compallm_restricted
    USING (compallm_rls.router_can_publish(router_id, (SELECT compallm_rls.organization_id())));
GRANT UPDATE (priority, weight), DELETE ON public.router_routes TO compallm_restricted;

CREATE FUNCTION public.check_facing_model_route() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    owner public.facing_models;
    candidate public.router_routes;
    action text;
    new_router boolean;
    restricted boolean := current_setting('role', true) = 'compallm_restricted';
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF NOT restricted THEN
            RETURN OLD;
        END IF;
        candidate := OLD;
        action := 'model.route.remove';
    ELSE
        candidate := NEW;
        action := CASE TG_OP WHEN 'INSERT' THEN 'model.route.add' ELSE 'model.route.update' END;
    END IF;

    SELECT model.* INTO owner FROM public.routers router
        JOIN public.facing_models model ON model.id = router.facing_model_revision_id
        WHERE router.id = candidate.router_id
            AND (model.router_id = router.id OR EXISTS (SELECT 1 FROM public.rules rule
                WHERE rule.facing_model_revision_id = model.id AND rule.router_id = router.id))
        FOR SHARE OF model;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'route requires a router owned by a facing model' USING ERRCODE = '23514';
    END IF;

    IF restricted THEN
        SELECT router.xmin = pg_current_xact_id_if_assigned()::xid INTO new_router
        FROM public.routers router WHERE router.id = candidate.router_id;
        IF (NOT (TG_OP = 'INSERT' AND coalesce(new_router, false)
                AND compallm_rls.organization_allowed('model.create')) AND NOT compallm_rls.allowed(
            'model.configuration.update', compallm_rls.entity('Model', owner.resource_id, owner.organization_id, owner.enabled)
        )) OR NOT compallm_rls.allowed(action, compallm_rls.entity(
            'Model', owner.resource_id, owner.organization_id, owner.enabled
        ), compallm_rls.load_entity('ProviderModel', owner.organization_id, candidate.integrated_model_id)) THEN
            RAISE EXCEPTION 'route change denied' USING ERRCODE = '42501';
        END IF;
    END IF;

    IF TG_OP = 'INSERT' THEN
        PERFORM 1 FROM public.integrated_models membership
        JOIN public.integrated_providers provider ON provider.id = membership.integrated_provider_id
        WHERE membership.id = NEW.integrated_model_id AND provider.organization_id = owner.organization_id
        FOR SHARE OF membership;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'route membership is outside the router organization' USING ERRCODE = '23514';
        END IF;
    ELSIF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.check_facing_model_route() FROM PUBLIC;
DROP TRIGGER check_router_route ON public.router_routes;
CREATE TRIGGER check_router_route BEFORE INSERT OR UPDATE OR DELETE ON public.router_routes
    FOR EACH ROW EXECUTE FUNCTION public.check_facing_model_route();
DROP FUNCTION public.check_router_route();

ALTER TABLE public.facing_models DROP COLUMN revision;

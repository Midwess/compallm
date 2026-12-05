CREATE FUNCTION compallm_rls.provider_scope(provider_id bigint) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.integrated_providers
        WHERE id = provider_id AND organization_id = compallm_rls.organization_id()
    );
$$;

CREATE FUNCTION compallm_rls.publish_model(candidate public.facing_models) RETURNS boolean
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    previous public.facing_models;
    resource jsonb;
    configuration_changed boolean;
    pricing_changed boolean;
BEGIN
    IF candidate.organization_id IS DISTINCT FROM compallm_rls.organization_id() THEN
        RETURN false;
    END IF;

    SELECT * INTO previous FROM public.facing_models
        WHERE resource_id = candidate.resource_id
        ORDER BY revision DESC LIMIT 1;
    IF NOT FOUND THEN
        RETURN candidate.revision = 1 AND compallm_rls.organization_allowed('model.create');
    END IF;
    IF previous.organization_id IS DISTINCT FROM candidate.organization_id
        OR candidate.revision <> previous.revision + 1 THEN
        RETURN false;
    END IF;

    resource := compallm_rls.entity(
        'Model', candidate.resource_id::bigint, candidate.organization_id, previous.enabled
    );
    configuration_changed :=
        (to_jsonb(previous) - ARRAY['id', 'revision', 'router_id', 'price_book_id', 'set_fields'])
        IS DISTINCT FROM
        (to_jsonb(candidate) - ARRAY['id', 'revision', 'router_id', 'price_book_id', 'set_fields']);
    pricing_changed := previous.price_book_id IS DISTINCT FROM candidate.price_book_id;
    IF previous.enabled AND NOT candidate.enabled
        AND (to_jsonb(previous) - ARRAY['id', 'revision', 'router_id', 'enabled'])
            = (to_jsonb(candidate) - ARRAY['id', 'revision', 'router_id', 'enabled']) THEN
        RETURN compallm_rls.allowed('model.delete', resource);
    END IF;
    RETURN (NOT configuration_changed OR compallm_rls.allowed('model.configuration.update', resource))
        AND (NOT pricing_changed OR compallm_rls.allowed('model.pricing.update', resource))
        AND (configuration_changed OR pricing_changed
            OR compallm_rls.allowed('model.configuration.update', resource));
END;
$$;

CREATE FUNCTION compallm_rls.copy_model_configuration(candidate_model bigint) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1
        FROM public.facing_models current_model
        JOIN public.facing_models previous_model ON previous_model.resource_id = current_model.resource_id
            AND previous_model.revision + 1 = current_model.revision
            AND previous_model.organization_id = current_model.organization_id
        WHERE current_model.id = candidate_model
            AND current_model.xmin = pg_current_xact_id_if_assigned()::xid
            AND current_model.organization_id = compallm_rls.organization_id()
            AND (
                compallm_rls.allowed('model.configuration.update', compallm_rls.entity(
                    'Model', previous_model.resource_id::bigint, previous_model.organization_id, previous_model.enabled
                ))
                OR compallm_rls.allowed('model.pricing.update', compallm_rls.entity(
                    'Model', previous_model.resource_id::bigint, previous_model.organization_id, previous_model.enabled
                ))
                OR (NOT current_model.enabled AND compallm_rls.allowed('model.delete', compallm_rls.entity(
                    'Model', previous_model.resource_id::bigint, previous_model.organization_id, previous_model.enabled
                )))
            )
    );
$$;

ALTER TABLE public.integrated_models ENABLE ROW LEVEL SECURITY;
CREATE POLICY compallm_scope ON public.integrated_models AS RESTRICTIVE FOR ALL TO compallm_restricted
    USING (compallm_rls.provider_scope(integrated_provider_id))
    WITH CHECK (compallm_rls.provider_scope(integrated_provider_id));
CREATE POLICY compallm_read ON public.integrated_models FOR SELECT TO compallm_restricted
    USING ((SELECT compallm_rls.organization_allowed('provider.model.read')));
CREATE POLICY compallm_insert ON public.integrated_models FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.allowed('provider.model.create', compallm_rls.load_entity(
        'Provider', (SELECT compallm_rls.organization_id()), integrated_provider_id
    )));
CREATE POLICY compallm_delete ON public.integrated_models FOR DELETE TO compallm_restricted
    USING (compallm_rls.allowed('provider.model.delete', compallm_rls.entity(
        'ProviderModel', id, (SELECT compallm_rls.organization_id()), true, integrated_provider_id
    )));
GRANT SELECT, INSERT, DELETE ON public.integrated_models TO compallm_restricted;

ALTER TABLE public.facing_models ENABLE ROW LEVEL SECURITY;
CREATE POLICY compallm_scope ON public.facing_models AS RESTRICTIVE FOR ALL TO compallm_restricted
    USING (organization_id = (SELECT compallm_rls.organization_id()))
    WITH CHECK (organization_id = (SELECT compallm_rls.organization_id()));
CREATE POLICY compallm_read ON public.facing_models FOR SELECT TO compallm_restricted
    USING ((SELECT compallm_rls.organization_allowed('model.read')));
CREATE POLICY compallm_insert ON public.facing_models FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.publish_model(facing_models));
GRANT SELECT, INSERT ON public.facing_models TO compallm_restricted;

ALTER TABLE public.routers ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.router_routes ENABLE ROW LEVEL SECURITY;

CREATE POLICY router_read ON public.routers FOR SELECT TO compallm_restricted
USING (organization_id = (SELECT compallm_rls.organization_id())
    AND (SELECT compallm_rls.organization_allowed('model.read')));

CREATE POLICY router_route_read ON public.router_routes FOR SELECT TO compallm_restricted
USING (EXISTS (SELECT 1 FROM public.routers WHERE id = router_routes.router_id));

CREATE FUNCTION compallm_rls.router_can_publish(candidate_router bigint, candidate_org bigint)
RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.routers router
        JOIN public.facing_models model ON model.id = router.facing_model_revision_id
        WHERE router.id = candidate_router AND router.organization_id = candidate_org
            AND model.xmin = pg_current_xact_id_if_assigned()::xid
            AND model.organization_id = compallm_rls.organization_id()
            AND (model.router_id = router.id OR EXISTS (
                SELECT 1 FROM public.rules rule
                WHERE rule.facing_model_revision_id = model.id AND rule.router_id = router.id
            ))
    );
$$;
REVOKE ALL ON FUNCTION compallm_rls.router_can_publish(bigint, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION compallm_rls.router_can_publish(bigint, bigint) TO compallm_restricted;

CREATE FUNCTION compallm_rls.publish_router(candidate public.routers) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.facing_models model
        LEFT JOIN public.facing_models previous ON previous.organization_id = model.organization_id
            AND previous.resource_id = model.resource_id AND previous.revision + 1 = model.revision
        LEFT JOIN public.rules current_rule ON current_rule.facing_model_revision_id = model.id
            AND current_rule.router_id = candidate.id
        LEFT JOIN public.rules previous_rule ON previous_rule.facing_model_revision_id = previous.id
            AND previous_rule.name = current_rule.name
        LEFT JOIN public.routers prior ON prior.id = CASE WHEN model.router_id = candidate.id
            THEN previous.router_id ELSE previous_rule.router_id END
        WHERE model.id = candidate.facing_model_revision_id
            AND model.organization_id = candidate.organization_id
            AND model.organization_id = compallm_rls.organization_id()
            AND model.xmin = pg_current_xact_id_if_assigned()::xid
            AND (model.router_id = candidate.id OR current_rule.id IS NOT NULL)
            AND (previous.id IS NULL
                OR (to_jsonb(prior) - ARRAY['id', 'facing_model_revision_id'])
                    = (to_jsonb(candidate) - ARRAY['id', 'facing_model_revision_id'])
                OR compallm_rls.allowed('model.configuration.update', compallm_rls.entity(
                    'Model', previous.resource_id::bigint, previous.organization_id, previous.enabled
                )))
    );
$$;

CREATE POLICY router_insert ON public.routers FOR INSERT TO compallm_restricted
WITH CHECK (compallm_rls.publish_router(routers));

CREATE POLICY router_route_insert ON public.router_routes FOR INSERT TO compallm_restricted
WITH CHECK (compallm_rls.router_can_publish(router_id, (SELECT compallm_rls.organization_id())));

GRANT SELECT, INSERT ON public.routers, public.router_routes TO compallm_restricted;

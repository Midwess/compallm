CREATE FUNCTION compallm_rls.provider_scope(provider_id bigint) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.integrated_providers
        WHERE id = provider_id AND organization_id = compallm_rls.organization_id()
    );
$$;

CREATE FUNCTION compallm_rls.publish_model(candidate public.models) RETURNS boolean
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    previous public.models;
    resource jsonb;
    configuration_changed boolean;
    pricing_changed boolean;
BEGIN
    IF candidate.organization_id IS DISTINCT FROM compallm_rls.organization_id() THEN
        RETURN false;
    END IF;

    SELECT * INTO previous FROM public.models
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
        (to_jsonb(previous) - ARRAY['id', 'revision', 'price_book_id', 'set_fields'])
        IS DISTINCT FROM
        (to_jsonb(candidate) - ARRAY['id', 'revision', 'price_book_id', 'set_fields']);
    pricing_changed := previous.price_book_id IS DISTINCT FROM candidate.price_book_id;
    IF previous.enabled AND NOT candidate.enabled
        AND (to_jsonb(previous) - ARRAY['id', 'revision', 'enabled'])
            = (to_jsonb(candidate) - ARRAY['id', 'revision', 'enabled']) THEN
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
        FROM public.models current_model
        JOIN public.models previous_model ON previous_model.resource_id = current_model.resource_id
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

CREATE FUNCTION compallm_rls.copy_model_route(candidate public.model_router) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT compallm_rls.copy_model_configuration(candidate.model_id)
        AND public.is_prior_model_route(candidate);
$$;

ALTER TABLE public.integrated_provider_models ENABLE ROW LEVEL SECURITY;
CREATE POLICY compallm_scope ON public.integrated_provider_models AS RESTRICTIVE FOR ALL TO compallm_restricted
    USING (compallm_rls.provider_scope(integrated_provider_id))
    WITH CHECK (compallm_rls.provider_scope(integrated_provider_id));
CREATE POLICY compallm_read ON public.integrated_provider_models FOR SELECT TO compallm_restricted
    USING ((SELECT compallm_rls.organization_allowed('provider.model.read')));
CREATE POLICY compallm_insert ON public.integrated_provider_models FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.allowed('provider.model.create', compallm_rls.load_entity(
        'Provider', (SELECT compallm_rls.organization_id()), integrated_provider_id
    )));
CREATE POLICY compallm_delete ON public.integrated_provider_models FOR DELETE TO compallm_restricted
    USING (compallm_rls.allowed('provider.model.delete', compallm_rls.entity(
        'ProviderModel', id, (SELECT compallm_rls.organization_id()), true, integrated_provider_id
    )));
GRANT SELECT, INSERT, DELETE ON public.integrated_provider_models TO compallm_restricted;

ALTER TABLE public.models ENABLE ROW LEVEL SECURITY;
CREATE POLICY compallm_scope ON public.models AS RESTRICTIVE FOR ALL TO compallm_restricted
    USING (organization_id = (SELECT compallm_rls.organization_id()))
    WITH CHECK (organization_id = (SELECT compallm_rls.organization_id()));
CREATE POLICY compallm_read ON public.models FOR SELECT TO compallm_restricted
    USING ((SELECT compallm_rls.organization_allowed('model.read')));
CREATE POLICY compallm_insert ON public.models FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.publish_model(models));
GRANT SELECT, INSERT ON public.models TO compallm_restricted;

ALTER TABLE public.model_router ENABLE ROW LEVEL SECURITY;
CREATE POLICY compallm_scope ON public.model_router AS RESTRICTIVE FOR ALL TO compallm_restricted
    USING (organization_id = (SELECT compallm_rls.organization_id()))
    WITH CHECK (organization_id = (SELECT compallm_rls.organization_id()));
CREATE POLICY compallm_read ON public.model_router FOR SELECT TO compallm_restricted
    USING ((SELECT compallm_rls.organization_allowed('model.read')));
CREATE POLICY compallm_insert ON public.model_router FOR INSERT TO compallm_restricted
    WITH CHECK (
        compallm_rls.copy_model_route(model_router)
        OR EXISTS (
            SELECT 1 FROM public.models m
            WHERE m.id = model_router.model_id AND m.organization_id = model_router.organization_id
                AND m.xmin = pg_current_xact_id_if_assigned()::xid
                AND compallm_rls.allowed(
                    'model.route.add',
                    compallm_rls.entity('Model', m.resource_id::bigint, m.organization_id, m.enabled),
                    compallm_rls.load_entity('ProviderModel', m.organization_id, model_router.target_id)
                )
        )
    );
GRANT SELECT, INSERT ON public.model_router TO compallm_restricted;

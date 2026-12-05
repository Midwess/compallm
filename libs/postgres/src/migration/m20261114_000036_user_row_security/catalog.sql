CREATE FUNCTION compallm_rls.catalog_write(owner_org bigint, owner_user bigint) RETURNS boolean
LANGUAGE sql STABLE SET search_path = pg_catalog AS $$
    SELECT coalesce(owner_org = compallm_rls.organization_id() AND (
        owner_user = compallm_rls.user_id() OR (owner_user IS NULL AND (
            compallm_rls.organization_allowed('provider.create')
            OR compallm_rls.organization_allowed('provider.configuration.update')
            OR compallm_rls.organization_allowed('provider.model.configuration.update')
            OR compallm_rls.organization_allowed('provider.model.pricing.update')
            OR compallm_rls.organization_allowed('model.create')
            OR compallm_rls.organization_allowed('model.pricing.update')
        ))
    ), false);
$$;

CREATE FUNCTION compallm_rls.catalog_child_visible(provider numeric, model numeric, proxy bigint, book numeric)
RETURNS boolean LANGUAGE sql STABLE SET search_path = pg_catalog AS $$
    SELECT EXISTS (SELECT 1 FROM public.catalog_providers WHERE id = provider)
        OR EXISTS (SELECT 1 FROM public.catalog_models WHERE id = model)
        OR EXISTS (SELECT 1 FROM public.facing_models WHERE id = proxy)
        OR EXISTS (SELECT 1 FROM public.price_books WHERE id = book);
$$;

CREATE FUNCTION compallm_rls.catalog_child_write(provider numeric, model numeric, book numeric)
RETURNS boolean LANGUAGE sql STABLE SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.catalog_providers WHERE id = provider
            AND xmin = pg_current_xact_id_if_assigned()::xid
            AND compallm_rls.catalog_write(organization_id, user_id)
    ) OR EXISTS (
        SELECT 1 FROM public.catalog_models WHERE id = model
            AND xmin = pg_current_xact_id_if_assigned()::xid
            AND compallm_rls.catalog_write(organization_id, user_id)
    ) OR EXISTS (
        SELECT 1 FROM public.price_books WHERE id = book
            AND xmin = pg_current_xact_id_if_assigned()::xid
            AND compallm_rls.catalog_write(organization_id, user_id)
    );
$$;

CREATE FUNCTION compallm_rls.copy_model_rule(candidate public.rules) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT compallm_rls.copy_model_configuration(candidate.facing_model_revision_id) AND EXISTS (
        SELECT 1 FROM public.facing_models current_model
        JOIN public.facing_models previous_model ON previous_model.resource_id = current_model.resource_id
            AND previous_model.revision + 1 = current_model.revision
            AND previous_model.organization_id = current_model.organization_id
        JOIN public.rules previous_rule ON previous_rule.facing_model_revision_id = previous_model.id
        WHERE current_model.id = candidate.facing_model_revision_id
            AND current_model.organization_id = compallm_rls.organization_id()
            AND (to_jsonb(previous_rule) - ARRAY['id', 'facing_model_revision_id', 'router_id'])
                = (to_jsonb(candidate) - ARRAY['id', 'facing_model_revision_id', 'router_id'])
    );
$$;

CREATE FUNCTION compallm_rls.copy_model_source(candidate public.default_sources) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT compallm_rls.copy_model_configuration(candidate.facing_model_revision_id) AND EXISTS (
        SELECT 1 FROM public.facing_models current_model
        JOIN public.facing_models previous_model ON previous_model.resource_id = current_model.resource_id
            AND previous_model.revision + 1 = current_model.revision
            AND previous_model.organization_id = current_model.organization_id
        JOIN public.default_sources previous_source ON previous_source.facing_model_revision_id = previous_model.id
        WHERE current_model.id = candidate.facing_model_revision_id
            AND current_model.organization_id = compallm_rls.organization_id()
            AND (to_jsonb(previous_source) - ARRAY['id', 'facing_model_revision_id'])
                = (to_jsonb(candidate) - ARRAY['id', 'facing_model_revision_id'])
    );
$$;

REVOKE ALL ON FUNCTION compallm_rls.copy_model_rule(public.rules) FROM PUBLIC;
REVOKE ALL ON FUNCTION compallm_rls.copy_model_source(public.default_sources) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION compallm_rls.copy_model_rule(public.rules) TO compallm_restricted;
GRANT EXECUTE ON FUNCTION compallm_rls.copy_model_source(public.default_sources) TO compallm_restricted;

REVOKE ALL ON FUNCTION compallm_rls.catalog_write(bigint, bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION compallm_rls.catalog_child_visible(numeric, numeric, bigint, numeric) FROM PUBLIC;
REVOKE ALL ON FUNCTION compallm_rls.catalog_child_write(numeric, numeric, numeric) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION compallm_rls.catalog_write(bigint, bigint) TO compallm_restricted;
GRANT EXECUTE ON FUNCTION compallm_rls.catalog_child_visible(numeric, numeric, bigint, numeric) TO compallm_restricted;
GRANT EXECUTE ON FUNCTION compallm_rls.catalog_child_write(numeric, numeric, numeric) TO compallm_restricted;

ALTER TABLE public.catalog_providers ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalog_read ON public.catalog_providers FOR SELECT TO compallm_restricted USING (
    organization_id IS NULL OR (
        organization_id = (SELECT compallm_rls.organization_id())
        AND (user_id IS NULL OR user_id = (SELECT compallm_rls.user_id()))
    )
);
CREATE POLICY catalog_insert ON public.catalog_providers FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.catalog_write(organization_id, user_id));

ALTER TABLE public.catalog_models ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalog_read ON public.catalog_models FOR SELECT TO compallm_restricted USING (
    organization_id IS NULL OR (
        organization_id = (SELECT compallm_rls.organization_id())
        AND (user_id IS NULL OR user_id = (SELECT compallm_rls.user_id()))
    )
);
CREATE POLICY catalog_insert ON public.catalog_models FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.catalog_write(organization_id, user_id));

ALTER TABLE public.price_books ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalog_read ON public.price_books FOR SELECT TO compallm_restricted USING (
    organization_id IS NULL OR (
        organization_id = (SELECT compallm_rls.organization_id())
        AND (user_id IS NULL OR user_id = (SELECT compallm_rls.user_id()))
    )
);
CREATE POLICY catalog_insert ON public.price_books FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.catalog_write(organization_id, user_id));

ALTER TABLE public.model_capabilities ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalog_read ON public.model_capabilities FOR SELECT TO compallm_restricted
    USING (EXISTS (SELECT 1 FROM public.catalog_models WHERE id = model_capabilities.model_id));
CREATE POLICY catalog_insert ON public.model_capabilities FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.catalog_child_write(NULL, model_id, NULL));

ALTER TABLE public.price_rates ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalog_read ON public.price_rates FOR SELECT TO compallm_restricted
    USING (EXISTS (SELECT 1 FROM public.price_books WHERE id = price_rates.price_book_id));
CREATE POLICY catalog_insert ON public.price_rates FOR INSERT TO compallm_restricted
    WITH CHECK (compallm_rls.catalog_child_write(NULL, NULL, price_book_id));

ALTER TABLE public.rules ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalog_read ON public.rules FOR SELECT TO compallm_restricted
    USING (compallm_rls.catalog_child_visible(catalog_provider_id, catalog_model_id, facing_model_revision_id, NULL));
CREATE POLICY catalog_insert ON public.rules FOR INSERT TO compallm_restricted
        WITH CHECK (
        compallm_rls.copy_model_rule(rules)
        OR compallm_rls.catalog_child_write(catalog_provider_id, catalog_model_id, NULL)
    );

ALTER TABLE public.default_sources ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalog_read ON public.default_sources FOR SELECT TO compallm_restricted
    USING (compallm_rls.catalog_child_visible(catalog_provider_id, catalog_model_id, facing_model_revision_id, price_book_id));
CREATE POLICY catalog_insert ON public.default_sources FOR INSERT TO compallm_restricted
        WITH CHECK (
        compallm_rls.copy_model_source(default_sources)
        OR compallm_rls.catalog_child_write(catalog_provider_id, catalog_model_id, price_book_id)
    );

GRANT SELECT, INSERT ON public.catalog_providers, public.catalog_models, public.model_capabilities,
    public.price_books, public.price_rates, public.rules, public.default_sources TO compallm_restricted;
GRANT USAGE ON SEQUENCE public.catalog_row_id_seq TO compallm_restricted;

CREATE FUNCTION public.catalog_reference_scope(
    owner_org bigint, owner_user bigint, reference_org bigint, reference_user bigint
) RETURNS boolean
LANGUAGE sql IMMUTABLE SET search_path = pg_catalog AS $$
    SELECT reference_org IS NULL OR coalesce(
        reference_org = owner_org AND (reference_user IS NULL OR reference_user = owner_user),
        false
    );
$$;

CREATE FUNCTION public.check_catalog_provider_scope() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.use_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.catalog_providers base
        WHERE base.id = NEW.use_id
            AND public.catalog_reference_scope(
                NEW.organization_id, NEW.user_id, base.organization_id, base.user_id
            )
    ) THEN
        RAISE EXCEPTION 'catalog provider base is outside its scope' USING ERRCODE = '23514';
    END IF;

    IF NEW.based_on_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.catalog_providers source
        WHERE source.id = NEW.based_on_id
            AND public.catalog_reference_scope(
                NEW.organization_id, NEW.user_id, source.organization_id, source.user_id
            )
    ) THEN
        RAISE EXCEPTION 'catalog provider source is outside its scope' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE FUNCTION public.check_catalog_model_scope() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.catalog_providers provider
        WHERE provider.id = NEW.provider_id
            AND public.catalog_reference_scope(
                NEW.organization_id, NEW.user_id, provider.organization_id, provider.user_id
            )
    ) THEN
        RAISE EXCEPTION 'catalog model provider is outside its scope' USING ERRCODE = '23514';
    END IF;

    IF NEW.based_on_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.catalog_models source
        WHERE source.id = NEW.based_on_id
            AND public.catalog_reference_scope(
                NEW.organization_id, NEW.user_id, source.organization_id, source.user_id
            )
    ) THEN
        RAISE EXCEPTION 'catalog model source is outside its scope' USING ERRCODE = '23514';
    END IF;

    IF NEW.use_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.catalog_models base
        WHERE base.id = NEW.use_id
            AND public.catalog_reference_scope(
                NEW.organization_id, NEW.user_id, base.organization_id, base.user_id
            )
    ) THEN
        RAISE EXCEPTION 'catalog model base is outside its scope' USING ERRCODE = '23514';
    END IF;

    IF NEW.price_book_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.price_books book
        WHERE book.id = NEW.price_book_id
            AND public.catalog_reference_scope(
                NEW.organization_id, NEW.user_id, book.organization_id, book.user_id
            )
    ) THEN
        RAISE EXCEPTION 'catalog model price book is outside its scope' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE FUNCTION public.check_facing_model_scope() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.model_catalog_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.catalog_models model
        WHERE model.id = NEW.model_catalog_id
            AND public.catalog_reference_scope(NEW.organization_id, NULL, model.organization_id, model.user_id)
    ) THEN
        RAISE EXCEPTION 'facing model catalog definition is outside its scope' USING ERRCODE = '23514';
    END IF;
    IF NEW.price_book_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.price_books book
        WHERE book.id = NEW.price_book_id
            AND public.catalog_reference_scope(NEW.organization_id, NULL, book.organization_id, book.user_id)
    ) THEN
        RAISE EXCEPTION 'facing model price book is outside its scope' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE FUNCTION public.check_installed_provider_scope() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.catalog_providers provider
        WHERE provider.id = NEW.provider_catalog_id
            AND public.catalog_reference_scope(
                NEW.organization_id, NULL, provider.organization_id, provider.user_id
            )
    ) THEN
        RAISE EXCEPTION 'installed provider definition is outside its scope' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE FUNCTION public.check_installed_model_scope() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM public.integrated_providers provider
        JOIN public.catalog_providers current_provider ON current_provider.id = provider.provider_catalog_id
        JOIN public.catalog_models model ON model.id = NEW.model_catalog_id
        JOIN public.catalog_providers model_provider ON model_provider.id = model.provider_id
        LEFT JOIN public.catalog_providers current_origin ON current_origin.id = current_provider.based_on_id
        LEFT JOIN public.catalog_providers model_origin ON model_origin.id = model_provider.based_on_id
        WHERE provider.id = NEW.integrated_provider_id
            AND public.catalog_reference_scope(provider.organization_id, NULL, model.organization_id, model.user_id)
            AND coalesce(current_origin.resource_id, current_provider.resource_id)
                = coalesce(model_origin.resource_id, model_provider.resource_id)
    ) THEN
        RAISE EXCEPTION 'installed model does not belong to its provider' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER catalog_provider_scope
    BEFORE INSERT OR UPDATE OF organization_id, user_id, based_on_id, use_id
    ON public.catalog_providers FOR EACH ROW EXECUTE FUNCTION public.check_catalog_provider_scope();
CREATE TRIGGER catalog_model_scope
    BEFORE INSERT OR UPDATE OF organization_id, user_id, provider_id, based_on_id, use_id, price_book_id
    ON public.catalog_models FOR EACH ROW EXECUTE FUNCTION public.check_catalog_model_scope();
CREATE TRIGGER facing_model_scope
    BEFORE INSERT OR UPDATE OF organization_id, model_catalog_id, price_book_id
    ON public.facing_models FOR EACH ROW EXECUTE FUNCTION public.check_facing_model_scope();
CREATE TRIGGER installed_provider_scope
    BEFORE INSERT OR UPDATE OF organization_id, provider_catalog_id
    ON public.integrated_providers FOR EACH ROW EXECUTE FUNCTION public.check_installed_provider_scope();
CREATE TRIGGER installed_model_scope
    BEFORE INSERT OR UPDATE OF integrated_provider_id, model_catalog_id
    ON public.integrated_models FOR EACH ROW EXECUTE FUNCTION public.check_installed_model_scope();

CREATE FUNCTION public.check_router_route() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    owner public.facing_models;
    previous public.facing_models;
    previous_route public.router_routes;
    rule_name text;
    action text;
BEGIN
    SELECT model.* INTO owner FROM public.routers router
        JOIN public.facing_models model ON model.id = router.facing_model_revision_id
        WHERE router.id = NEW.router_id
            AND (model.router_id = router.id OR EXISTS (SELECT 1 FROM public.rules rule
                WHERE rule.facing_model_revision_id = model.id AND rule.router_id = router.id))
            AND NOT EXISTS (SELECT 1 FROM public.facing_models newer
                WHERE newer.resource_id = model.resource_id AND newer.organization_id = model.organization_id
                    AND newer.revision > model.revision)
    ;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'route requires a current router' USING ERRCODE = '23514';
    END IF;

    IF current_setting('role', true) = 'compallm_restricted' THEN
        SELECT * INTO previous FROM public.facing_models
        WHERE resource_id = owner.resource_id AND organization_id = owner.organization_id
            AND revision < owner.revision ORDER BY revision DESC LIMIT 1;
        SELECT rule.name INTO rule_name FROM public.rules rule WHERE rule.router_id = NEW.router_id;
        SELECT route.* INTO previous_route FROM public.router_routes route
        WHERE route.name = NEW.name AND route.router_id = CASE WHEN rule_name IS NULL THEN previous.router_id
            ELSE (SELECT rule.router_id FROM public.rules rule
                WHERE rule.facing_model_revision_id = previous.id AND rule.name = rule_name) END;
        IF previous_route.integrated_model_id IS DISTINCT FROM NEW.integrated_model_id THEN
            action := 'model.route.add';
        ELSIF (previous_route.priority, previous_route.weight) IS DISTINCT FROM (NEW.priority, NEW.weight) THEN
            action := 'model.route.update';
        END IF;
        IF action IS NOT NULL AND NOT compallm_rls.allowed(action, compallm_rls.entity(
            'Model', owner.resource_id::bigint, owner.organization_id, coalesce(previous.enabled, owner.enabled)
        ), compallm_rls.load_entity('ProviderModel', owner.organization_id, NEW.integrated_model_id)) THEN
            RAISE EXCEPTION 'route change denied' USING ERRCODE = '42501';
        END IF;
    END IF;

    PERFORM 1
    FROM public.integrated_models membership
    JOIN public.integrated_providers provider ON provider.id = membership.integrated_provider_id
    JOIN public.routers router ON router.id = NEW.router_id AND router.organization_id = provider.organization_id
    WHERE membership.id = NEW.integrated_model_id FOR SHARE OF membership;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'route membership is outside the router organization' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.check_router_route() FROM PUBLIC;
CREATE TRIGGER check_router_route BEFORE INSERT ON public.router_routes
    FOR EACH ROW EXECUTE FUNCTION public.check_router_route();

CREATE FUNCTION public.restrict_routed_membership_changes() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF (OLD.integrated_provider_id, OLD.model_catalog_id) IS DISTINCT FROM
        (NEW.integrated_provider_id, NEW.model_catalog_id)
        AND EXISTS (SELECT 1 FROM public.router_routes WHERE integrated_model_id = OLD.id) THEN
        RAISE EXCEPTION 'remove or replace routes using this integration first'
            USING ERRCODE = '23503', CONSTRAINT = 'router_routes_integrated_model_fk';
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.restrict_routed_membership_changes() FROM PUBLIC;
CREATE TRIGGER restrict_routed_membership_changes BEFORE UPDATE OF integrated_provider_id, model_catalog_id
    ON public.integrated_models FOR EACH ROW EXECUTE FUNCTION public.restrict_routed_membership_changes();

CREATE FUNCTION public.publish_router_routes() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE previous public.facing_models;
DECLARE removed_model_id bigint;
DECLARE resource jsonb;
BEGIN
    IF EXISTS (SELECT 1 FROM public.rules rule
        WHERE rule.facing_model_revision_id = NEW.id AND rule.router_id = NEW.router_id) THEN
        RAISE EXCEPTION 'the default router cannot also be a rule replacement' USING ERRCODE = '23514';
    END IF;

    SELECT * INTO previous FROM public.facing_models
    WHERE resource_id = NEW.resource_id AND organization_id = NEW.organization_id
        AND revision < NEW.revision ORDER BY revision DESC LIMIT 1;

    IF current_setting('role', true) = 'compallm_restricted' THEN
        resource := compallm_rls.entity('Model', NEW.resource_id::bigint,
            NEW.organization_id, coalesce(previous.enabled, NEW.enabled));
        FOR removed_model_id IN
            WITH old_routes AS (
                SELECT route.*, rule.name AS rule_name
                FROM public.router_routes route
                JOIN public.routers router ON router.id = route.router_id
                LEFT JOIN public.rules rule ON rule.router_id = router.id
                WHERE router.facing_model_revision_id = previous.id
            ), new_routes AS (
                SELECT route.*, rule.name AS rule_name
                FROM public.router_routes route
                JOIN public.routers router ON router.id = route.router_id
                LEFT JOIN public.rules rule ON rule.router_id = router.id
                WHERE router.facing_model_revision_id = NEW.id
            )
            SELECT prior.integrated_model_id
            FROM old_routes prior LEFT JOIN new_routes next_route
                ON prior.name = next_route.name
                AND (prior.rule_name IS NULL) = (next_route.rule_name IS NULL)
                AND coalesce(prior.rule_name, '') = coalesce(next_route.rule_name, '')
            WHERE prior.integrated_model_id IS DISTINCT FROM next_route.integrated_model_id
        LOOP
            IF NOT compallm_rls.allowed('model.route.remove', resource,
                compallm_rls.load_entity('ProviderModel', NEW.organization_id, removed_model_id)) THEN
                RAISE EXCEPTION 'route change denied' USING ERRCODE = '42501';
            END IF;
        END LOOP;
    END IF;

    DELETE FROM public.router_routes route USING public.routers router
    WHERE route.router_id = router.id AND router.facing_model_revision_id = previous.id;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.publish_router_routes() FROM PUBLIC;
CREATE CONSTRAINT TRIGGER publish_router_routes AFTER INSERT ON public.facing_models
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.publish_router_routes();

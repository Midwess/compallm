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

CREATE FUNCTION public.check_logical_model_scope() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.model_catalog_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.catalog_models model
        WHERE model.id = NEW.model_catalog_id
            AND public.catalog_reference_scope(NEW.organization_id, NULL, model.organization_id, model.user_id)
    ) THEN
        RAISE EXCEPTION 'logical model catalog definition is outside its scope' USING ERRCODE = '23514';
    END IF;
    IF NEW.price_book_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.price_books book
        WHERE book.id = NEW.price_book_id
            AND public.catalog_reference_scope(NEW.organization_id, NULL, book.organization_id, book.user_id)
    ) THEN
        RAISE EXCEPTION 'logical model price book is outside its scope' USING ERRCODE = '23514';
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

CREATE FUNCTION public.is_prior_model_route(candidate public.model_router) RETURNS boolean
LANGUAGE sql STABLE SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1
        FROM public.models current_model
        JOIN public.models previous_model ON previous_model.resource_id = current_model.resource_id
            AND previous_model.revision + 1 = current_model.revision
            AND previous_model.organization_id = current_model.organization_id
        JOIN public.model_router previous_route ON previous_route.model_id = previous_model.id
        LEFT JOIN public.rules previous_rule ON previous_rule.id = previous_route.rule_id
        LEFT JOIN public.rules current_rule ON current_rule.id = candidate.rule_id
        WHERE current_model.id = candidate.model_id
            AND current_model.organization_id = candidate.organization_id
            AND (
                previous_route.rule_id IS NULL AND candidate.rule_id IS NULL
                OR previous_rule.id IS NOT NULL AND current_rule.id IS NOT NULL
                    AND (to_jsonb(previous_rule) - ARRAY['id', 'model_id'])
                        = (to_jsonb(current_rule) - ARRAY['id', 'model_id'])
            )
            AND (to_jsonb(previous_route) - ARRAY['id', 'model_id', 'rule_id'])
                = (to_jsonb(candidate) - ARRAY['id', 'model_id', 'rule_id'])
    );
$$;

CREATE FUNCTION public.check_model_router_scope() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.integrated_provider_model_id IS NOT NULL THEN
        IF NOT EXISTS (
            SELECT 1
            FROM public.integrated_provider_models target
            JOIN public.integrated_providers provider ON provider.id = target.integrated_provider_id
            WHERE target.id = NEW.integrated_provider_model_id
                AND target.model_catalog_id = NEW.model_catalog_id
                AND provider.id = NEW.integrated_provider_id
                AND provider.organization_id = NEW.organization_id
        ) THEN
            RAISE EXCEPTION 'route target does not match the installed model and organization' USING ERRCODE = '23514';
        END IF;
    ELSIF TG_OP = 'INSERT' AND NOT public.is_prior_model_route(NEW) THEN
        RAISE EXCEPTION 'new route target requires a live installation or a matching prior route' USING ERRCODE = '23514';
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
CREATE TRIGGER logical_model_scope
    BEFORE INSERT OR UPDATE OF organization_id, model_catalog_id, price_book_id
    ON public.models FOR EACH ROW EXECUTE FUNCTION public.check_logical_model_scope();
CREATE TRIGGER installed_provider_scope
    BEFORE INSERT OR UPDATE OF organization_id, provider_catalog_id
    ON public.integrated_providers FOR EACH ROW EXECUTE FUNCTION public.check_installed_provider_scope();
CREATE TRIGGER installed_model_scope
    BEFORE INSERT OR UPDATE OF integrated_provider_id, model_catalog_id
    ON public.integrated_provider_models FOR EACH ROW EXECUTE FUNCTION public.check_installed_model_scope();
CREATE TRIGGER model_router_scope
    BEFORE INSERT OR UPDATE OF organization_id, integrated_provider_id, integrated_provider_model_id, model_catalog_id
    ON public.model_router FOR EACH ROW EXECUTE FUNCTION public.check_model_router_scope();

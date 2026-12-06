CREATE FUNCTION compallm_rls.guard_columns() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
DECLARE before_row jsonb; after_row jsonb;
BEGIN
  IF current_user <> 'compallm_restricted' AND (NOT pg_has_role(current_user, 'compallm_restricted', 'USAGE') OR EXISTS (SELECT 1 FROM pg_roles WHERE rolname = current_user AND rolsuper)) THEN
    IF TG_OP = 'DELETE' THEN RETURN OLD; ELSE RETURN NEW; END IF;
  END IF;
  IF TG_TABLE_NAME = 'organization_roles' THEN
    IF TG_OP = 'INSERT' THEN
      IF NEW.org_owner THEN RAISE EXCEPTION 'owner role creation denied' USING ERRCODE = '42501'; END IF;
      RETURN NEW;
    ELSIF TG_OP = 'DELETE' THEN
      IF OLD.org_owner THEN RAISE EXCEPTION 'owner role deletion denied' USING ERRCODE = '42501'; END IF;
      RETURN OLD;
    END IF;
  END IF;
  before_row := to_jsonb(OLD); after_row := to_jsonb(NEW);
  CASE TG_TABLE_NAME
    WHEN 'organizations' THEN
      IF (before_row - ARRAY['name','status']::text[]) IS DISTINCT FROM (after_row - ARRAY['name','status']::text[]) THEN RAISE EXCEPTION 'immutable columns changed' USING ERRCODE = '42501'; END IF;
      IF (before_row->'name' IS DISTINCT FROM after_row->'name' OR before_row->'status' IS DISTINCT FROM after_row->'status') AND NOT (compallm_rls.allowed('organization.settings.update', compallm_rls.entity('Organization', OLD.id, OLD.id)) AND compallm_rls.allowed('organization.settings.update', compallm_rls.entity('Organization', NEW.id, NEW.id))) THEN RAISE EXCEPTION 'column permission denied' USING ERRCODE = '42501'; END IF;
    WHEN 'organization_roles' THEN
      IF (before_row - ARRAY['name','description','cedar_source']::text[]) IS DISTINCT FROM (after_row - ARRAY['name','description','cedar_source']::text[]) THEN RAISE EXCEPTION 'immutable columns changed' USING ERRCODE = '42501'; END IF;
      IF (before_row->'name' IS DISTINCT FROM after_row->'name' OR before_row->'description' IS DISTINCT FROM after_row->'description') AND NOT (compallm_rls.allowed('role.metadata.update', compallm_rls.entity('Role', OLD.id, OLD.organization_id)) AND compallm_rls.allowed('role.metadata.update', compallm_rls.entity('Role', NEW.id, NEW.organization_id))) THEN RAISE EXCEPTION 'column permission denied' USING ERRCODE = '42501'; END IF;
      IF (before_row->'cedar_source' IS DISTINCT FROM after_row->'cedar_source') AND NOT (compallm_rls.allowed('role.policy.update', compallm_rls.entity('Role', OLD.id, OLD.organization_id)) AND compallm_rls.allowed('role.policy.update', compallm_rls.entity('Role', NEW.id, NEW.organization_id))) THEN RAISE EXCEPTION 'column permission denied' USING ERRCODE = '42501'; END IF;
    WHEN 'organization_groups' THEN
      IF (before_row - ARRAY['name','description']::text[]) IS DISTINCT FROM (after_row - ARRAY['name','description']::text[]) THEN RAISE EXCEPTION 'immutable columns changed' USING ERRCODE = '42501'; END IF;
      IF (before_row->'name' IS DISTINCT FROM after_row->'name' OR before_row->'description' IS DISTINCT FROM after_row->'description') AND NOT (compallm_rls.allowed('group.metadata.update', compallm_rls.entity('Group', OLD.id, OLD.organization_id)) AND compallm_rls.allowed('group.metadata.update', compallm_rls.entity('Group', NEW.id, NEW.organization_id))) THEN RAISE EXCEPTION 'column permission denied' USING ERRCODE = '42501'; END IF;
    WHEN 'integrated_providers' THEN
      IF (before_row - ARRAY['name','provider_catalog_id','credentials']::text[]) IS DISTINCT FROM (after_row - ARRAY['name','provider_catalog_id','credentials']::text[]) THEN RAISE EXCEPTION 'immutable columns changed' USING ERRCODE = '42501'; END IF;
      IF (OLD.name IS DISTINCT FROM NEW.name OR OLD.provider_catalog_id IS DISTINCT FROM NEW.provider_catalog_id)
          AND NOT compallm_rls.allowed('provider.configuration.update', compallm_rls.entity('Provider', OLD.id, OLD.organization_id)) THEN
          RAISE EXCEPTION 'column permission denied' USING ERRCODE = '42501';
      END IF;
      IF OLD.credentials IS DISTINCT FROM NEW.credentials
          AND NOT compallm_rls.allowed('provider.credential.replace', compallm_rls.entity('Provider', OLD.id, OLD.organization_id)) THEN
          RAISE EXCEPTION 'column permission denied' USING ERRCODE = '42501';
      END IF;
    ELSE RAISE EXCEPTION 'unsupported protected update' USING ERRCODE = '42501';
  END CASE;
  RETURN NEW;
END $$;
CREATE TRIGGER compallm_columns BEFORE UPDATE ON public.organizations FOR EACH ROW EXECUTE FUNCTION compallm_rls.guard_columns();
CREATE TRIGGER compallm_columns BEFORE INSERT OR UPDATE OR DELETE ON public.organization_roles FOR EACH ROW EXECUTE FUNCTION compallm_rls.guard_columns();
CREATE TRIGGER compallm_columns BEFORE UPDATE ON public.organization_groups FOR EACH ROW EXECUTE FUNCTION compallm_rls.guard_columns();
CREATE TRIGGER compallm_columns BEFORE UPDATE ON public.integrated_providers FOR EACH ROW EXECUTE FUNCTION compallm_rls.guard_columns();
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA compallm_rls FROM PUBLIC;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA compallm_rls TO compallm_restricted;

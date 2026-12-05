ALTER TABLE public.facing_models ADD CONSTRAINT facing_models_router_owner
    FOREIGN KEY (id, router_id) REFERENCES public.routers (facing_model_revision_id, id)
    DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE public.rules ADD CONSTRAINT rules_router_owner
    FOREIGN KEY (facing_model_revision_id, router_id)
    REFERENCES public.routers (facing_model_revision_id, id) DEFERRABLE INITIALLY DEFERRED;

CREATE VIEW public.sequence_owner_view AS SELECT 1 AS id;
CREATE MATERIALIZED VIEW public.sequence_owner_mv AS SELECT 1 AS id;
CREATE SEQUENCE public.view_counter OWNED BY public.sequence_owner_view.id;
CREATE TEMP SEQUENCE sequence_owner_view;

CREATE VIEW public.cascade_owner AS
    SELECT id FROM public.sequence_owner_view
    WHERE NULL::public.sequence_owner_view IS NULL;
CREATE SEQUENCE public.cascade_counter OWNED BY public.cascade_owner.id;
CREATE TABLE public.sequence_consumer (id bigint DEFAULT nextval('public.cascade_counter'));
DROP VIEW public.cascade_owner CASCADE;

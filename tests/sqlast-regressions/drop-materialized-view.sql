CREATE MATERIALIZED VIEW public.mv_root AS SELECT 1 AS n;
CREATE VIEW public.mv_child AS SELECT n FROM public.mv_root;
CREATE MATERIALIZED VIEW public.mv_leaf AS SELECT n FROM public.mv_child;
CREATE INDEX mv_leaf_index ON public.mv_leaf (n);
DROP MATERIALIZED VIEW public.mv_root CASCADE;
CREATE MATERIALIZED VIEW public.mv_root AS SELECT 'new'::text AS n;

CREATE MATERIALIZED VIEW public.mv_group AS SELECT 1 AS n;
CREATE MATERIALIZED VIEW public.mv_group_child AS SELECT n FROM public.mv_group;
CREATE INDEX mv_group_index ON public.mv_group_child (n);
DROP MATERIALIZED VIEW IF EXISTS public.mv_group, public.mv_group_child, public.mv_absent RESTRICT;

CREATE MATERIALIZED VIEW public.mv_retained AS SELECT 1 AS n;
CREATE VIEW public.mv_retained_child AS SELECT n FROM public.mv_retained;
CREATE MATERIALIZED VIEW public.mv_atomic AS SELECT 1 AS n;

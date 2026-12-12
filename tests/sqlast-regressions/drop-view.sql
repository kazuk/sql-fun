CREATE VIEW public.drop_view_base AS SELECT 1 AS value;
CREATE VIEW public.drop_view_child AS
    SELECT value FROM public.drop_view_base
    WHERE NULL::public.drop_view_base IS NULL;
CREATE MATERIALIZED VIEW public.drop_view_leaf AS
    SELECT value FROM public.drop_view_child
    WHERE NULL::public.drop_view_child IS NULL;
CREATE INDEX drop_view_leaf_idx ON public.drop_view_leaf (value);
DROP VIEW public.drop_view_base CASCADE;
CREATE VIEW public.drop_view_base AS SELECT 'recreated'::text AS value;

CREATE VIEW public.drop_view_group AS SELECT 1 AS value;
CREATE VIEW public.drop_view_group_child AS
    SELECT value FROM public.drop_view_group
    WHERE NULL::public.drop_view_group IS NULL;
DROP VIEW IF EXISTS public.drop_view_group, public.drop_view_group_child, public.drop_view_group, public.drop_view_missing;

CREATE VIEW public.drop_view_retained AS SELECT 1 AS value;
CREATE VIEW public.drop_view_retained_child AS
    SELECT value FROM public.drop_view_retained
    WHERE NULL::public.drop_view_retained IS NULL;
CREATE TABLE public.drop_view_wrong_kind (value integer);

CREATE VIEW public.drop_view_row_type AS SELECT 1 AS n;
CREATE VIEW public.drop_view_default_owner AS SELECT true AS b;
ALTER VIEW public.drop_view_default_owner ALTER COLUMN b SET DEFAULT
    ((NULL::public.drop_view_row_type) IS NULL);
CREATE FUNCTION public.drop_view_sql_body() RETURNS integer LANGUAGE sql RETURN 1;
CREATE VIEW public.drop_view_unrelated AS SELECT 1 AS n;
DROP VIEW public.drop_view_unrelated;

CREATE VIEW public.drop_view_replaced_source AS SELECT 1 AS n;
CREATE VIEW public.drop_view_replaced AS
    SELECT n FROM public.drop_view_replaced_source
    WHERE NULL::public.drop_view_replaced_source IS NULL;
CREATE OR REPLACE VIEW public.drop_view_replaced AS SELECT 2 AS n;
DROP VIEW public.drop_view_replaced_source;

CREATE VIEW public.drop_view_signature_type AS SELECT 1 AS value;
CREATE FUNCTION public.drop_view_signature_consumer(public.drop_view_signature_type[])
RETURNS integer LANGUAGE sql AS 'SELECT 1';

CREATE VIEW public.drop_view_group_type AS SELECT 1 AS value;
CREATE VIEW public.drop_view_group_type_consumer AS
    SELECT NULL::public.drop_view_group_type AS value;
DROP VIEW public.drop_view_group_type, public.drop_view_group_type_consumer RESTRICT;

CREATE VIEW public.drop_view_surviving_type AS SELECT 1 AS value;
CREATE VIEW public.drop_view_surviving_type_consumer AS
    SELECT NULL::public.drop_view_surviving_type AS value;

CREATE DOMAIN public.index_flag AS boolean;
CREATE TABLE public.index_items (x integer, "TABLEOID" integer, enabled public.index_flag);
CREATE TABLE public.other_items (missing integer);
CREATE MATERIALIZED VIEW public.index_projection AS
    SELECT x, enabled FROM public.index_items;
CREATE VIEW public.index_view AS SELECT x FROM public.index_items;
CREATE TABLE public.index_parent (x integer) PARTITION BY RANGE (x);

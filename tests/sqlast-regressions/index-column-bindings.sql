CREATE DOMAIN public.index_flag AS boolean;
CREATE TABLE public.index_items (x integer, "TABLEOID" integer, enabled public.index_flag);
CREATE TABLE public.other_items (missing integer);

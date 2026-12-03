CREATE FUNCTION public.output520_table() RETURNS TABLE ("Mixed Name" integer, label text) LANGUAGE sql AS 'SELECT 1, NULL::text';
CREATE FUNCTION public.output520_inout(INOUT "Mixed Name" integer, OUT label text) LANGUAGE sql AS 'SELECT $1, NULL::text';
CREATE FUNCTION public.output520_scalar(INOUT value integer) LANGUAGE sql AS 'SELECT $1';
CREATE TABLE public.signature_source (items integer[]);
CREATE FUNCTION public.signature_array(items public.signature_source.items%TYPE) RETURNS pg_catalog._int4 LANGUAGE sql AS 'SELECT items';
CREATE FUNCTION public.signature_output() RETURNS TABLE ("Array Items" integer[], label text) LANGUAGE sql AS 'SELECT ARRAY[1], NULL::text';
CREATE FUNCTION public.signature_out(OUT items integer[]) LANGUAGE sql AS 'SELECT ARRAY[1]';

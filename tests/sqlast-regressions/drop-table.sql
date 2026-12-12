CREATE TABLE public.drop_table_removed(id serial PRIMARY KEY);
CREATE VIEW public.drop_table_removed_view AS
    SELECT id FROM public.drop_table_removed
    WHERE NULL::public.drop_table_removed IS NULL;
DROP TABLE public.drop_table_removed CASCADE;

CREATE TABLE public.drop_table_reused(old_column serial);
DROP TABLE public.drop_table_reused;
CREATE TABLE public.drop_table_reused(value text NOT NULL);

CREATE TABLE public.drop_table_retained(id integer);
CREATE VIEW public.drop_table_retained_view AS
    SELECT id FROM public.drop_table_retained
    WHERE NULL::public.drop_table_retained IS NULL;

CREATE TABLE public.drop_table_row(id integer);
CREATE TABLE public.drop_table_row_consumer(
    retained integer NOT NULL,
    scalar_value public.drop_table_row,
    array_value public.drop_table_row[],
    tail text
);
CREATE TABLE public.drop_table_nested_consumer(value public.drop_table_row_consumer);
CREATE VIEW public.drop_table_column_view AS
    SELECT array_value FROM public.drop_table_row_consumer;
DROP TABLE public.drop_table_row CASCADE;

CREATE TABLE public.drop_signature_row (id integer);
CREATE DOMAIN public.drop_signature_domain AS public.drop_signature_row[];
CREATE TYPE public.drop_composite AS (
    first integer,
    removed public.drop_signature_row,
    removed_array public.drop_signature_row[],
    last text
);
CREATE TYPE public.drop_empty_composite AS (removed public.drop_signature_row);
CREATE FUNCTION public.drop_signature(
    public.drop_signature_row, public.drop_signature_row[]
) RETURNS integer LANGUAGE sql AS 'SELECT 1';
CREATE FUNCTION public.drop_signature(integer)
RETURNS integer LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION public.drop_array_result()
RETURNS public.drop_signature_domain LANGUAGE sql
AS 'SELECT NULL::public.drop_signature_domain';
CREATE FUNCTION public.drop_out_result(OUT removed public.drop_signature_row, OUT value integer)
LANGUAGE sql AS 'SELECT NULL::public.drop_signature_row, 1';
CREATE VIEW public.drop_signature_view AS
    SELECT public.drop_signature(NULL::public.drop_signature_row,
                                 NULL::public.drop_signature_row[]) AS value;
CREATE VIEW public.drop_composite_member AS
    SELECT (NULL::public.drop_composite).removed IS NULL AS value;
CREATE VIEW public.keep_composite_member AS
    SELECT (NULL::public.drop_composite).first AS value;
DROP TABLE public.drop_signature_row CASCADE;

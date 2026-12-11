CREATE TYPE public.removed_type AS ENUM ('old');
DROP TYPE public.removed_type;

CREATE TYPE public.recreated_type AS ENUM ('old');
DROP TYPE public.recreated_type;
CREATE TYPE public.recreated_type AS (replacement integer);

CREATE DOMAIN public.removed_domain AS integer;
DROP DOMAIN public.removed_domain;

CREATE TYPE public.restricted_type AS ENUM ('used');
CREATE TABLE public.type_consumer (values public.restricted_type[]);

CREATE VIEW public.view_row AS SELECT 1 AS x;
CREATE MATERIALIZED VIEW public.materialized_row AS SELECT 1 AS x;

CREATE TYPE public.default_only_type AS ENUM ('ok');
CREATE TABLE public.default_type_consumer (
    value integer DEFAULT CASE WHEN NULL::public.default_only_type[] IS NULL THEN 1 ELSE 0 END
);

CREATE TYPE public.cast_source AS ENUM ('item');
CREATE TYPE public.cast_target AS ENUM ('item');
CREATE CAST (public.cast_source[] AS public.cast_target) WITH INOUT;

CREATE TYPE public.blocked_type AS ENUM ('item');
CREATE TABLE public.blocked_type_consumer (value integer);
CREATE RULE blocked_type_guard AS ON UPDATE TO public.blocked_type_consumer
    DO ALSO SELECT NULL::public.blocked_type;

CREATE TYPE public.attribute_type AS ENUM ('item');
CREATE TYPE public.surviving_composite AS (removed public.attribute_type, retained integer);
DROP TYPE public.attribute_type CASCADE;

CREATE TYPE public.column_type AS ENUM ('item');
CREATE TABLE public.surviving_table (
    first integer,
    removed public.column_type[],
    generated integer GENERATED ALWAYS AS (
        CASE WHEN NULL::public.column_type[] IS NULL THEN 1 ELSE 0 END
    ) STORED,
    last integer,
    CONSTRAINT surviving_table_pk PRIMARY KEY (first, removed)
);
CREATE INDEX surviving_table_removed ON public.surviving_table (removed);
CREATE VIEW public.column_consumer AS
    SELECT removed IS NULL AS absent FROM public.surviving_table;
CREATE VIEW public.column_downstream AS SELECT * FROM public.column_consumer;
DROP TYPE public.column_type CASCADE;

CREATE TYPE public.cascade_cast_source AS ENUM ('old');
CREATE TYPE public.cascade_cast_target AS ENUM ('new');
CREATE CAST (public.cascade_cast_source AS public.cascade_cast_target)
WITH INOUT AS IMPLICIT;
DROP TYPE public.cascade_cast_source CASCADE;
CREATE TYPE public.cascade_cast_source AS ENUM ('new');

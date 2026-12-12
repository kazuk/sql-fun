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
    SELECT removed IS NULL AS absent FROM public.surviving_table
    WHERE NULL::public.column_type[] IS NULL;
CREATE VIEW public.column_downstream AS
    SELECT * FROM public.column_consumer
    WHERE NULL::public.column_consumer IS NULL;
DROP TYPE public.column_type CASCADE;

CREATE TYPE public.cascade_cast_source AS ENUM ('old');
CREATE TYPE public.cascade_cast_target AS ENUM ('new');
CREATE CAST (public.cascade_cast_source AS public.cascade_cast_target)
WITH INOUT AS IMPLICIT;
DROP TYPE public.cascade_cast_source CASCADE;
CREATE TYPE public.cascade_cast_source AS ENUM ('new');

CREATE FUNCTION public.type_drop_audit() RETURNS trigger
    LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';

CREATE TYPE public.trigger_only_type AS ENUM ('item');
CREATE TABLE public.trigger_type_owner (value integer);
CREATE TRIGGER type_guard BEFORE UPDATE ON public.trigger_type_owner FOR EACH ROW
    WHEN (NULL::public.trigger_only_type[] IS NULL)
    EXECUTE FUNCTION public.type_drop_audit();

CREATE TYPE public.removed_trigger_type AS ENUM ('item');
CREATE VIEW public.trigger_view_owner AS SELECT 1 AS value;
CREATE TRIGGER type_guard AFTER UPDATE ON public.trigger_view_owner FOR EACH STATEMENT
    WHEN (NULL::public.removed_trigger_type[] IS NULL)
    EXECUTE FUNCTION public.type_drop_audit();
DROP VIEW public.trigger_view_owner RESTRICT;
DROP TYPE public.removed_trigger_type RESTRICT;

CREATE TYPE public.cascaded_trigger_type AS ENUM ('item');
CREATE TABLE public.trigger_view_base (value integer);
CREATE VIEW public.cascaded_trigger_view AS
    SELECT value FROM public.trigger_view_base
    WHERE NULL::public.trigger_view_base IS NULL;
CREATE TRIGGER type_guard AFTER UPDATE ON public.cascaded_trigger_view FOR EACH STATEMENT
    WHEN (NULL::public.cascaded_trigger_type[] IS NULL)
    EXECUTE FUNCTION public.type_drop_audit();
DROP TABLE public.trigger_view_base CASCADE;
DROP TYPE public.cascaded_trigger_type RESTRICT;

CREATE TYPE public.view_rule_type AS ENUM ('item');
CREATE VIEW public.rule_owner AS SELECT 1 AS value;
CREATE RULE audit AS ON UPDATE TO public.rule_owner
    DO ALSO SELECT NULL::public.view_rule_type;
DROP VIEW public.rule_owner RESTRICT;

CREATE TYPE public.cascaded_view_rule_type AS ENUM ('item');
CREATE TABLE public.rule_view_source (value integer);
CREATE VIEW public.cascaded_rule_owner AS
    SELECT value FROM public.rule_view_source
    WHERE NULL::public.rule_view_source IS NULL;
CREATE RULE audit AS ON UPDATE TO public.cascaded_rule_owner
    DO ALSO SELECT NULL::public.cascaded_view_rule_type;
DROP TABLE public.rule_view_source CASCADE;

CREATE TYPE public.view_default_guard AS ENUM ('item');
CREATE VIEW public.restricted_default_view AS SELECT true AS value;
ALTER VIEW public.restricted_default_view ALTER COLUMN value SET DEFAULT
    (NULL::public.view_default_guard[] IS NULL);

CREATE TYPE public.view_default_cascade AS ENUM ('item');
CREATE VIEW public.surviving_default_view AS SELECT 1::integer AS value;
ALTER VIEW public.surviving_default_view ALTER COLUMN value SET DEFAULT
    (CASE WHEN NULL::public.view_default_cascade[] IS NULL THEN 2 ELSE 3 END);
DROP TYPE public.view_default_cascade CASCADE;

CREATE EXTENSION member_probe;
CREATE EXTENSION other_probe;
CREATE FUNCTION public.member_probe() RETURNS integer LANGUAGE sql AS 'SELECT 1';
CREATE FUNCTION public.member_probe(text) RETURNS text LANGUAGE sql AS 'SELECT $1';
ALTER EXTENSION member_probe ADD FUNCTION public.member_probe();
CREATE FUNCTION public.former_member() RETURNS integer LANGUAGE sql AS 'SELECT 2';
ALTER EXTENSION member_probe ADD FUNCTION public.former_member();
ALTER EXTENSION member_probe DROP FUNCTION public.former_member();
ALTER EXTENSION other_probe ADD FUNCTION public.membership_released_member();
ALTER EXTENSION member_probe ADD CAST (integer AS bigint);
ALTER EXTENSION member_probe DROP CAST (integer AS bigint);
ALTER EXTENSION member_probe ADD OPERATOR pg_catalog.+ (integer, integer);
ALTER EXTENSION member_probe DROP OPERATOR pg_catalog.+ (integer, integer);
ALTER EXTENSION member_probe ADD OPERATOR pg_catalog.- (NONE, integer);
ALTER EXTENSION member_probe DROP OPERATOR pg_catalog.- (NONE, integer);
ALTER EXTENSION member_probe ADD COLLATION pg_catalog."C";
ALTER EXTENSION member_probe DROP COLLATION pg_catalog."C";
ALTER EXTENSION member_probe ADD OPERATOR CLASS pg_catalog.int4_ops USING btree;
ALTER EXTENSION member_probe DROP OPERATOR CLASS pg_catalog.int4_ops USING btree;
ALTER EXTENSION member_probe ADD AGGREGATE pg_catalog.sum(integer);
ALTER EXTENSION member_probe DROP FUNCTION pg_catalog.sum(integer);
CREATE SCHEMA membership_schema;
ALTER EXTENSION member_probe ADD SCHEMA membership_schema;
ALTER EXTENSION member_probe DROP SCHEMA membership_schema;
CREATE DOMAIN public.membership_domain AS integer;
ALTER EXTENSION member_probe ADD DOMAIN public.membership_domain;
ALTER EXTENSION member_probe DROP TYPE public.membership_domain;
CREATE TABLE public.membership_table (id integer);
ALTER EXTENSION member_probe ADD TABLE public.membership_table;
ALTER TABLE public.membership_table RENAME TO membership_renamed_table;
ALTER EXTENSION member_probe DROP TABLE public.membership_renamed_table;
CREATE SEQUENCE public.membership_sequence;
ALTER EXTENSION member_probe ADD SEQUENCE public.membership_sequence;
ALTER EXTENSION member_probe DROP SEQUENCE public.membership_sequence;
CREATE VIEW public.membership_view AS SELECT 1 AS value;
ALTER EXTENSION member_probe ADD VIEW public.membership_view;
ALTER EXTENSION member_probe DROP VIEW public.membership_view;
CREATE TYPE public.member_cast_source AS ENUM ('one');
CREATE TYPE public.member_cast_target AS ENUM ('one');
CREATE CAST (public.member_cast_source AS public.member_cast_target) WITH INOUT;
ALTER EXTENSION member_probe ADD CAST (public.member_cast_source AS public.member_cast_target);
CREATE FUNCTION public.transform_from(internal) RETURNS internal LANGUAGE internal IMMUTABLE AS 'varchar_support';
CREATE FUNCTION public.transform_to(internal) RETURNS integer LANGUAGE internal STABLE AS 'int4in';
CREATE TRANSFORM FOR integer LANGUAGE sql (FROM SQL WITH FUNCTION public.transform_from(internal), TO SQL WITH FUNCTION public.transform_to(internal));
ALTER EXTENSION member_probe ADD TRANSFORM FOR pg_catalog.int4 LANGUAGE sql;
ALTER EXTENSION member_probe DROP TRANSFORM FOR integer LANGUAGE sql;
ALTER EXTENSION other_probe ADD TRANSFORM FOR int LANGUAGE sql;
CREATE EXTENSION schema_probe;
CREATE SCHEMA enclosed;
CREATE TABLE enclosed.payload (id integer);
ALTER EXTENSION schema_probe ADD SCHEMA enclosed;
CREATE EXTENSION pinned_probe;
ALTER EXTENSION pinned_probe ADD SCHEMA pg_catalog;
CREATE EXTENSION search_bundle;
CREATE SCHEMA search_objects;
CREATE FOREIGN DATA WRAPPER schema_wrapper;
CREATE SERVER schema_server FOREIGN DATA WRAPPER schema_wrapper;
CREATE FOREIGN TABLE search_objects.remote_data (id integer) SERVER schema_server;
CREATE FUNCTION public.schema_lexize(internal, internal, internal, internal)
  RETURNS internal AS 'dsimple_lexize' LANGUAGE internal;
CREATE FUNCTION public.schema_start(internal, int4)
  RETURNS internal AS 'prsd_start' LANGUAGE internal;
CREATE FUNCTION public.schema_token(internal, internal, internal)
  RETURNS internal AS 'prsd_nexttoken' LANGUAGE internal;
CREATE FUNCTION public.schema_end(internal)
  RETURNS void AS 'prsd_end' LANGUAGE internal;
CREATE FUNCTION public.schema_types(internal)
  RETURNS internal AS 'prsd_lextype' LANGUAGE internal;
CREATE TEXT SEARCH TEMPLATE search_objects.simple (LEXIZE = public.schema_lexize);
ALTER EXTENSION search_bundle ADD SCHEMA search_objects;
CREATE TEXT SEARCH DICTIONARY search_objects.words (TEMPLATE = search_objects.simple);
CREATE TEXT SEARCH PARSER search_objects.tokens (
  START = public.schema_start, GETTOKEN = public.schema_token,
  END = public.schema_end, LEXTYPES = public.schema_types
);
CREATE TEXT SEARCH CONFIGURATION search_objects.config (PARSER = search_objects.tokens);
DROP EXTENSION search_bundle CASCADE;
CREATE SCHEMA search_objects;
CREATE EXTENSION transform_bundle;
CREATE TRANSFORM FOR smallint LANGUAGE sql (FROM SQL WITH FUNCTION public.transform_from(internal));
CREATE TRANSFORM FOR smallint LANGUAGE internal (FROM SQL WITH FUNCTION public.transform_from(internal));
CREATE TRANSFORM FOR bigint LANGUAGE internal (FROM SQL WITH FUNCTION public.transform_from(internal));
ALTER EXTENSION transform_bundle ADD TRANSFORM FOR int2 LANGUAGE internal;
ALTER EXTENSION transform_bundle ADD TRANSFORM FOR smallint LANGUAGE sql;
ALTER EXTENSION transform_bundle DROP TRANSFORM FOR int2 LANGUAGE sql;
DROP EXTENSION transform_bundle RESTRICT;

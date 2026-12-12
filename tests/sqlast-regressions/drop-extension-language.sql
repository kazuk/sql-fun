CREATE LANGUAGE "Cross Language" HANDLER pg_catalog.plpgsql_call_handler;
ALTER EXTENSION lo ADD PROCEDURAL LANGUAGE "Cross Language";
CREATE FUNCTION public.language_consumer(integer) RETURNS integer
    LANGUAGE "Cross Language" AS 'BEGIN RETURN $1; END';
CREATE FUNCTION public.language_consumer(text) RETURNS text LANGUAGE sql AS 'SELECT $1';
ALTER EXTENSION unaccent ADD FUNCTION public.language_consumer(integer);
DROP EXTENSION lo CASCADE;

CREATE LANGUAGE detached_language HANDLER pg_catalog.plpgsql_call_handler;
ALTER EXTENSION hstore ADD LANGUAGE detached_language;
CREATE FUNCTION public.detached_consumer() RETURNS integer
    LANGUAGE detached_language AS 'BEGIN RETURN 1; END';
ALTER EXTENSION hstore DROP LANGUAGE detached_language;
DROP EXTENSION hstore;

CREATE LANGUAGE pinned_peer HANDLER pg_catalog.plpgsql_call_handler;
ALTER EXTENSION cube ADD LANGUAGE pinned_peer;
ALTER EXTENSION cube ADD LANGUAGE sql;

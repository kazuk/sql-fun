CREATE TABLE public.oid_alias_source (id integer);
CREATE TABLE public."OID Reference" (id integer);
CREATE FUNCTION public.oid_alias_ref(integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT $1';
CREATE FUNCTION public.oid_alias_ref(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT $1';

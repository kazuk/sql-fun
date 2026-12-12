CREATE TABLE public.oid_alias_source (id integer);
CREATE TABLE public."OID Reference" (id integer);
CREATE FUNCTION public.oid_alias_ref(integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT $1';
CREATE FUNCTION public.oid_alias_ref(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT $1';
CREATE TABLE public.oid_alias_assignments (target regclass);
CREATE FUNCTION public.oid_alias_compare(regclass, regclass) RETURNS boolean LANGUAGE sql IMMUTABLE AS 'SELECT true';
CREATE OPERATOR public.=== (LEFTARG = regclass, RIGHTARG = regclass, FUNCTION = public.oid_alias_compare);

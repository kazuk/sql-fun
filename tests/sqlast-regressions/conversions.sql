CREATE SCHEMA conversion_other;
CREATE FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean)
  RETURNS integer AS 'callback_fixture' LANGUAGE C;
CREATE FUNCTION public.callback(integer) RETURNS integer LANGUAGE SQL AS 'SELECT $1';
CREATE FUNCTION public.wrong_return(integer, integer, cstring, internal, integer, boolean)
  RETURNS text AS 'callback_fixture' LANGUAGE C;
CREATE DEFAULT CONVERSION public.existing FOR 'KOI8R' TO 'WIN1251' FROM public.callback;
CREATE EXTENSION conversion_probe;
CREATE DEFAULT CONVERSION public.member FOR 'WIN1251' TO 'KOI8R' FROM public.callback;
ALTER EXTENSION conversion_probe ADD CONVERSION public.member;
DROP EXTENSION conversion_probe;
CREATE EXTENSION callback_probe;
ALTER EXTENSION callback_probe ADD FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean);
CREATE EXTENSION sibling_probe;
ALTER EXTENSION sibling_probe ADD FUNCTION public.callback(integer);
CREATE CONVERSION public.published FOR 'KOI8R' TO 'WIN1251' FROM pg_catalog.koi8r_to_win1251;
CREATE SCHEMA conversion_drop;
CREATE DEFAULT CONVERSION conversion_drop.recreated
  FOR 'KOI8R' TO 'WIN1251' FROM pg_catalog.koi8r_to_win1251;
DROP CONVERSION conversion_drop.recreated;
CREATE DEFAULT CONVERSION conversion_drop.recreated
  FOR 'KOI8R' TO 'WIN1251' FROM pg_catalog.koi8r_to_win1251;
CREATE EXTENSION conversion_owner;
CREATE CONVERSION public.attached FOR 'KOI8R' TO 'WIN1251' FROM pg_catalog.koi8r_to_win1251;
ALTER EXTENSION conversion_owner ADD CONVERSION public.attached;

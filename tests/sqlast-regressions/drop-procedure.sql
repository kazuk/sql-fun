CREATE PROCEDURE public.p(integer) LANGUAGE sql AS 'SELECT 1';
CREATE PROCEDURE public.p(text) LANGUAGE sql AS 'SELECT 1';
CREATE PROCEDURE public.p() LANGUAGE sql AS 'SELECT 1';
CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 1';
CREATE PROCEDURE public.overlap(IN x integer, OUT y text) LANGUAGE sql AS 'SELECT $1::text';
CREATE PROCEDURE public.overlap(integer, text) LANGUAGE sql AS 'SELECT 1';
DROP PROCEDURE IF EXISTS public.absent, public.p(integer), public.p(integer) CASCADE;

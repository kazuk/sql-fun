CREATE TABLE public.identifier_fixture (id integer);
CREATE FUNCTION public.identifier_trigger() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';

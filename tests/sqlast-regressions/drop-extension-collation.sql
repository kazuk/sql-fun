CREATE TABLE public.collation_survivor(keep integer NOT NULL,
    payload text COLLATE pg_catalog."C.utf8");
CREATE DOMAIN public.collation_domain AS text COLLATE pg_catalog."C.utf8";
CREATE VIEW public.collation_view AS SELECT 'value' COLLATE pg_catalog."C.utf8" AS value;
ALTER EXTENSION lo ADD COLLATION pg_catalog."C.utf8";
DROP EXTENSION lo CASCADE;

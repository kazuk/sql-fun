CREATE COLLATION public."Original" (locale = 'C');
CREATE COLLATION public.copied FROM public."Original";
DROP COLLATION public."Original";
CREATE COLLATION IF NOT EXISTS public.copied FROM pg_catalog."C";
CREATE TABLE public.collation_survivor(keep integer NOT NULL,
    payload text COLLATE public.copied);
DROP COLLATION IF EXISTS public.absent, public.copied CASCADE;
CREATE COLLATION public."Original" (provider = icu, locale = 'offline-X');
CREATE COLLATION public.retained FROM public."Original";
ALTER EXTENSION lo ADD COLLATION public."Original";
DROP EXTENSION lo CASCADE;

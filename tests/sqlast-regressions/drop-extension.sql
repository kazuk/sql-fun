CREATE TABLE public.drop_extension_survivor(keep integer NOT NULL, payload public.lo);
CREATE TABLE public.drop_extension_blocker(payload public.hstore);
DROP EXTENSION IF EXISTS missing_extension, "lo", lo CASCADE;
CREATE VIEW public.drop_extension_routine_consumer AS
    SELECT public.similarity('word', 'words') AS score;

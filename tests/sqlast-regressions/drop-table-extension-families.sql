CREATE TABLE public.hstore_target(id serial);
ALTER EXTENSION hstore ADD SEQUENCE public.hstore_target_id_seq;
DROP TABLE public.hstore_target CASCADE;

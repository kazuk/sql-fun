CREATE TABLE public.cascade_target(id serial);
CREATE TABLE public.cascade_survivor(keep integer NOT NULL, payload public.lo);
ALTER EXTENSION lo ADD SEQUENCE public.cascade_target_id_seq;
ALTER EXTENSION lo ADD COLLATION pg_catalog."C.utf8";
DROP TABLE public.cascade_target CASCADE;
CREATE TABLE public.cascade_target(reused integer NOT NULL);

CREATE TABLE public.hstore_target(id serial);
ALTER EXTENSION hstore ADD SEQUENCE public.hstore_target_id_seq;
CREATE TABLE public.hstore_survivor(keep integer NOT NULL, payload public.hstore);

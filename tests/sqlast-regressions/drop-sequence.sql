CREATE SEQUENCE public."Dropped.Sequence";
DROP SEQUENCE public."Dropped.Sequence";
CREATE TABLE public.sequence_owner (id serial);
CREATE TABLE public.sequence_dependent (id serial);
DROP SEQUENCE public.sequence_owner_id_seq CASCADE;

CREATE SEQUENCE public."Dropped.Sequence";
DROP SEQUENCE public."Dropped.Sequence";
CREATE TABLE public.sequence_owner (id serial);
CREATE TABLE public.sequence_dependent (id serial);
DROP SEQUENCE public.sequence_owner_id_seq CASCADE;

CREATE SEQUENCE public.view_restrict_seq;
CREATE VIEW public.view_restrict AS
  SELECT nextval('public.view_restrict_seq'::regclass) AS id;

CREATE SEQUENCE public.view_cascade_seq;
CREATE VIEW public.view_cascade AS
  SELECT nextval('public.view_cascade_seq'::regclass) AS id;
DROP SEQUENCE public.view_cascade_seq CASCADE;

CREATE SEQUENCE public.view_runtime_seq;
CREATE VIEW public.view_runtime AS
  SELECT nextval('public.view_runtime_seq'::text) AS id;
DROP SEQUENCE public.view_runtime_seq RESTRICT;

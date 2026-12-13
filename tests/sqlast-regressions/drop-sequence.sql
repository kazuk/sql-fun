CREATE SEQUENCE public."Dropped.Sequence";
DROP SEQUENCE public."Dropped.Sequence";
CREATE TABLE public.sequence_owner (id serial);
CREATE TABLE public.sequence_dependent (id serial);
DROP SEQUENCE public.sequence_owner_id_seq CASCADE;

CREATE SEQUENCE public.view_restrict_seq;
CREATE VIEW public.view_restrict AS
  SELECT nextval('public.view_restrict_seq'::regclass) AS id;
ALTER SEQUENCE public.view_restrict_seq RENAME TO renamed_view_restrict_seq;
ALTER VIEW public.view_restrict ALTER COLUMN id SET DEFAULT 1;
CREATE SEQUENCE public.view_restrict_seq;

CREATE SEQUENCE public.view_cascade_seq;
CREATE VIEW public.view_cascade AS
  SELECT nextval('public.view_cascade_seq'::regclass) AS id;
ALTER SEQUENCE public.view_cascade_seq RENAME TO renamed_view_cascade_seq;
ALTER VIEW public.view_cascade ALTER COLUMN id SET DEFAULT 1;
DROP SEQUENCE public.renamed_view_cascade_seq CASCADE;

CREATE SEQUENCE public.view_runtime_seq;
CREATE VIEW public.view_runtime AS
  SELECT nextval('public.view_runtime_seq'::text) AS id;
DROP SEQUENCE public.view_runtime_seq RESTRICT;

CREATE SEQUENCE public.generated_sequence;
CREATE TABLE public.generated_sequence_consumer (
  id integer,
  had_sequence boolean GENERATED ALWAYS AS
    ('public.generated_sequence'::regclass IS NOT NULL) STORED
);
ALTER TABLE public.generated_sequence_consumer ALTER COLUMN had_sequence DROP EXPRESSION;

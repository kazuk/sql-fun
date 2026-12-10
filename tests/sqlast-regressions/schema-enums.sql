CREATE TYPE public.status AS ENUM ('ready');
CREATE TYPE other_status AS ENUM ('ready');
CREATE TABLE public.enum_items (
  status public.status,
  other other_status
);
CREATE FUNCTION public.enum_identity(public.status) RETURNS public.status
  LANGUAGE sql IMMUTABLE AS 'SELECT $1';
CREATE TYPE public.stage AS ENUM ('', 'later');
CREATE DOMAIN public.stage_alias AS public.stage;
CREATE TABLE public.stage_items (stage public.stage, stages public.stage[], alias public.stage_alias);
ALTER TYPE public.stage RENAME TO phase;
ALTER DOMAIN public.stage_alias RENAME TO phase_alias;
ALTER TYPE public.phase ADD VALUE 'first' BEFORE '';
ALTER TYPE public.phase RENAME VALUE '' TO 'middle';
ALTER TYPE public.phase ADD VALUE IF NOT EXISTS 'first' AFTER 'absent';
CREATE TYPE public.stage AS ENUM ('replacement');

CREATE TYPE public.cast_mood AS ENUM ('ready');
CREATE TYPE public.cast_target AS ENUM ('ready');
CREATE CAST (public.cast_mood AS public.cast_target) WITH INOUT AS IMPLICIT;
CREATE FUNCTION public.consume_cast(public.cast_target) RETURNS integer
  LANGUAGE sql IMMUTABLE AS 'SELECT 1';
ALTER TYPE public.cast_mood RENAME TO cast_state;
CREATE TYPE public.cast_mood AS ENUM ('replacement');

CREATE TYPE public._array_state AS ENUM ('occupied');
CREATE TYPE public.array_mood AS ENUM ('initial');
ALTER TYPE public.array_mood RENAME TO array_state;
CREATE TYPE public.array_mood AS ENUM ('replacement');

CREATE TYPE public.signature_mood AS ENUM ('ready');
CREATE FUNCTION public.classify(public.signature_mood) RETURNS integer
  LANGUAGE sql IMMUTABLE AS 'SELECT 1';
CREATE TABLE public.signature_rows (value public.signature_mood);
CREATE FUNCTION public.project_signature()
  RETURNS TABLE (value public.signature_mood, ordinal integer)
  LANGUAGE sql STABLE AS 'SELECT value, 1 FROM public.signature_rows';
ALTER TYPE public.signature_mood RENAME TO signature_state;
CREATE TYPE public.signature_mood AS ENUM ('replacement');
CREATE FUNCTION public.classify(public.signature_mood) RETURNS text
  LANGUAGE sql IMMUTABLE AS 'SELECT ''replacement''::text';

CREATE TYPE public.operator_mood AS ENUM ('ready');
CREATE FUNCTION public.compare_mood(public.operator_mood, public.operator_mood) RETURNS boolean
  LANGUAGE sql IMMUTABLE AS 'SELECT true';
CREATE OPERATOR public.%% (
  LEFTARG = public.operator_mood,
  RIGHTARG = public.operator_mood,
  FUNCTION = public.compare_mood
);
ALTER TYPE public.operator_mood RENAME TO operator_state;
CREATE TYPE public.operator_mood AS ENUM ('replacement');
CREATE FUNCTION public.compare_mood(public.operator_mood, public.operator_mood) RETURNS text
  LANGUAGE sql IMMUTABLE AS 'SELECT ''replacement''::text';
CREATE OPERATOR public.%% (
  LEFTARG = public.operator_mood,
  RIGHTARG = public.operator_mood,
  FUNCTION = public.compare_mood
);

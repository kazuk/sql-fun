CREATE TYPE public.status AS ENUM ('ready');
CREATE TYPE other_status AS ENUM ('ready');
CREATE TABLE public.enum_items (
  status public.status,
  other other_status
);
CREATE FUNCTION public.enum_identity(public.status) RETURNS public.status
  LANGUAGE sql IMMUTABLE AS 'SELECT $1';
CREATE TYPE public.stage AS ENUM ('', 'later');
CREATE TYPE public.stage_destination AS ENUM ('later');
CREATE CAST (public.stage AS public.stage_destination) WITH INOUT AS IMPLICIT;
CREATE FUNCTION public.stage_dispatch(public.stage) RETURNS integer
  LANGUAGE sql IMMUTABLE AS 'SELECT 1';
CREATE DOMAIN public.stage_alias AS public.stage;
CREATE TABLE public.stage_items (stage public.stage, stages public.stage[], alias public.stage_alias);
CREATE FUNCTION public.stage_retired(public.stage) RETURNS integer
  LANGUAGE sql IMMUTABLE AS 'SELECT 1';
DROP FUNCTION public.stage_retired(public.stage);
CREATE TYPE public._phase AS ENUM ('reserved');
ALTER TYPE public.stage RENAME TO phase;
ALTER DOMAIN public.stage_alias RENAME TO phase_alias;
ALTER TYPE public.phase ADD VALUE 'first' BEFORE '';
ALTER TYPE public.phase RENAME VALUE '' TO 'middle';
ALTER TYPE public.phase ADD VALUE IF NOT EXISTS 'first' AFTER 'absent';
CREATE TYPE public.stage AS ENUM ('replacement');
CREATE FUNCTION public.stage_dispatch(public.stage) RETURNS text
  LANGUAGE sql IMMUTABLE AS 'SELECT ''replacement''::text';
CREATE VIEW public.enum_ready AS
  SELECT status = 'ready' AS ready FROM public.enum_items;
ALTER TABLE public.enum_items ADD CONSTRAINT enum_status_ready
  CHECK (status = 'ready');

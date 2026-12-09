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

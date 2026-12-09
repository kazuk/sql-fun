-- Offline analysis does not require catalog entries for base-type callbacks.
CREATE TYPE public.base_value;
CREATE TYPE public.base_value (
  INPUT = public."BaseValueIn",
  OUTPUT = public."BaseValueOut",
  INTERNALLENGTH = VARIABLE,
  STORAGE = extended,
  CATEGORY = 'SS',
  COLLATABLE = true
);
CREATE FUNCTION public.base_value_out(public.base_value) RETURNS cstring
  LANGUAGE internal IMMUTABLE STRICT AS 'textout';
CREATE FUNCTION public.base_value_send(public.base_value) RETURNS bytea
  LANGUAGE internal IMMUTABLE STRICT AS 'textsend';
CREATE FUNCTION public.base_value_recv(internal) RETURNS public.base_value
  LANGUAGE internal IMMUTABLE STRICT AS 'textrecv';
CREATE FUNCTION public.base_value_recv(internal, oid, int4) RETURNS public.base_value
  LANGUAGE internal IMMUTABLE STRICT AS 'textrecv';
CREATE FUNCTION public.base_value_recv3(internal, oid, int4) RETURNS public.base_value
  LANGUAGE internal IMMUTABLE STRICT AS 'textrecv';
CREATE FUNCTION public.base_value_analyze(internal) RETURNS bool
  LANGUAGE internal AS 'range_typanalyze';
CREATE FUNCTION public.base_value_subscript(internal) RETURNS internal
  LANGUAGE internal AS 'jsonb_subscript_handler';
ALTER TYPE public.base_value SET (SEND = public.base_value_send, STORAGE = main);
ALTER TYPE base_value SET (STORAGE = external, SEND = NONE);
CREATE TABLE public.base_values (
  item public.base_value COLLATE "C",
  items public.base_value[]
);

CREATE FUNCTION public.implicit_value_in(cstring) RETURNS public.implicit_value
  LANGUAGE internal IMMUTABLE STRICT AS 'textin';
CREATE FUNCTION public.implicit_value_out(public.implicit_value) RETURNS cstring
  LANGUAGE internal IMMUTABLE STRICT AS 'textout';
CREATE TYPE public.implicit_value (
  INPUT = public.implicit_value_in,
  OUTPUT = public.implicit_value_out,
  LIKE = public.base_value,
  STORAGE = extended
);
CREATE TABLE public.implicit_values (
  item public.implicit_value,
  items public.implicit_value[]
);

CREATE FUNCTION public.like_value_in(cstring) RETURNS public.like_value
  LANGUAGE internal IMMUTABLE STRICT AS 'textin';
CREATE FUNCTION public.like_value_out(public.like_value) RETURNS cstring
  LANGUAGE internal IMMUTABLE STRICT AS 'textout';
CREATE TYPE public.like_value (
  INPUT = public.like_value_in,
  STORAGE = external,
  LIKE = implicit_value,
  OUTPUT = public.like_value_out
);
CREATE TABLE public.like_values (item public.like_value);
CREATE TYPE public.missing_like;

CREATE TYPE public.inherited_fixed;
CREATE TYPE public.inherited_fixed (
  INPUT = fixed_in, OUTPUT = fixed_out, LIKE = pg_catalog.int4
);
CREATE TYPE public.overridden_layout;
CREATE TYPE public.overridden_layout (
  INPUT = override_in, OUTPUT = override_out, INTERNALLENGTH = VARIABLE,
  ALIGNMENT = double, PASSEDBYVALUE = false, STORAGE = plain,
  LIKE = pg_catalog.int4
);
CREATE TYPE public.inherited_varlena;
CREATE TYPE public.inherited_varlena (
  INPUT = varlena_in, OUTPUT = varlena_out, LIKE = public.base_value
);

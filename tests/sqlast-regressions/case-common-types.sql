CREATE DOMAIN public.amount AS integer;
CREATE DOMAIN public.amount_array AS integer[];

CREATE TYPE public.cast_source_1332 AS ENUM ('one');
CREATE TYPE public.cast_target_1332 AS ENUM ('one');
CREATE FUNCTION public.to_target_1332(public.cast_source_1332)
RETURNS public.cast_target_1332 LANGUAGE sql STRICT
AS 'SELECT NULL::public.cast_target_1332';
CREATE CAST (public.cast_source_1332 AS public.cast_target_1332)
WITH FUNCTION public.to_target_1332(public.cast_source_1332) AS IMPLICIT;
CREATE TABLE public.cast_inputs_1332 (
    src public.cast_source_1332 NOT NULL,
    dst public.cast_target_1332 NOT NULL,
    narrow smallint NOT NULL,
    wide integer NOT NULL
);

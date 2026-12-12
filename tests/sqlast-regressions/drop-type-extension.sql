CREATE TYPE public.cascade_source AS ENUM ('ok');
CREATE TYPE public.cascade_target AS ENUM ('ok');
CREATE CAST (public.cascade_source AS public.cascade_target) WITH INOUT;
ALTER EXTENSION lo ADD CAST (public.cascade_source AS public.cascade_target);
DROP TYPE public.cascade_source CASCADE;

CREATE TYPE public.restrict_source AS ENUM ('ok');
CREATE TYPE public.restrict_target AS ENUM ('ok');
CREATE CAST (public.restrict_source AS public.restrict_target) WITH INOUT;
ALTER EXTENSION hstore ADD CAST (public.restrict_source AS public.restrict_target);

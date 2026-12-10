CREATE TYPE public.removed_type AS ENUM ('old');
DROP TYPE public.removed_type;

CREATE TYPE public.recreated_type AS ENUM ('old');
DROP TYPE public.recreated_type;
CREATE TYPE public.recreated_type AS (replacement integer);

CREATE DOMAIN public.removed_domain AS integer;
DROP DOMAIN public.removed_domain;

CREATE TYPE public.restricted_type AS ENUM ('used');
CREATE TABLE public.type_consumer (values public.restricted_type[]);

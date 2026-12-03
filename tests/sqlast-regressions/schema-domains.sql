CREATE DOMAIN public.amount AS integer;
CREATE DOMAIN public.nested_amount AS public.amount;
CREATE DOMAIN public.amounts AS integer[];

CREATE DOMAIN public.bool_domain AS boolean;
CREATE TABLE public.predicate_flags (flag public.bool_domain);

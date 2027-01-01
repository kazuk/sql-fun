CREATE SCHEMA pending;
CREATE FUNCTION public.iop(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION public.bop(integer, integer) RETURNS boolean LANGUAGE sql AS 'SELECT $1 = $2';
CREATE OPERATOR public.%% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.iop,
    COMMUTATOR=OPERATOR(pending.##));
CREATE OPERATOR pending.<#> (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.iop,
    COMMUTATOR=OPERATOR(pending.<#>));
CREATE OPERATOR pending.=== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.bop,
    COMMUTATOR=OPERATOR(pending.~~), NEGATOR=OPERATOR(public.!==));
CREATE OPERATOR pending.~~ (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.bop,
    COMMUTATOR=OPERATOR(pending.===));
CREATE OPERATOR public.!== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.bop,
    NEGATOR=OPERATOR(pending.===));
ALTER SCHEMA pending RENAME TO moved;
CREATE OPERATOR moved.## (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.iop);
CREATE SCHEMA pending;
CREATE OPERATOR pending.## (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.iop);

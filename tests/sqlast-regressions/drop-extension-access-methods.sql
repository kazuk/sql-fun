CREATE ACCESS METHOD "Project Table" TYPE TABLE HANDLER heap_tableam_handler;
CREATE ACCESS METHOD project_index TYPE INDEX HANDLER hashhandler;
ALTER EXTENSION lo ADD ACCESS METHOD "Project Table";
ALTER EXTENSION lo ADD ACCESS METHOD project_index;
CREATE TABLE public.method_table (id integer NOT NULL) USING "Project Table";
CREATE TABLE public.indexed_table (id integer NOT NULL);
CREATE OPERATOR FAMILY public.method_family USING project_index;
CREATE OPERATOR CLASS public.method_class DEFAULT FOR TYPE integer
    USING project_index FAMILY public.method_family
    AS OPERATOR 1 = (integer, integer), FUNCTION 1 hashint4(integer);
CREATE INDEX method_index ON public.indexed_table USING project_index (id);
CREATE TABLE public.method_ctas USING "Project Table" AS SELECT 1 AS id;
CREATE MATERIALIZED VIEW public.method_view USING "Project Table" AS SELECT 1 AS id;
ALTER MATERIALIZED VIEW public.method_view OWNER TO postgres;
CREATE ACCESS METHOD "Preserved Table" TYPE TABLE HANDLER heap_tableam_handler;
ALTER EXTENSION cube ADD ACCESS METHOD heap;
DROP EXTENSION lo CASCADE;

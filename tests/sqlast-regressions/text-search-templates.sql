CREATE SCHEMA "Search";
CREATE FUNCTION "Search"."Lexize"(internal, internal, internal, internal)
  RETURNS internal AS 'callback_fixture' LANGUAGE C;
CREATE FUNCTION public.init_callback(internal)
  RETURNS internal AS 'callback_fixture' LANGUAGE C;
CREATE FUNCTION public.bad_result(internal, internal, internal, internal)
  RETURNS int4 AS 'callback_fixture' LANGUAGE C;
CREATE TEXT SEARCH TEMPLATE public.existing (LEXIZE = "Search"."Lexize");
CREATE TEXT SEARCH TEMPLATE public.removed_template
  (INIT = public.init_callback, LEXIZE = "Search"."Lexize");
CREATE TEXT SEARCH DICTIONARY public.removed_dictionary (TEMPLATE = public.removed_template);
ALTER EXTENSION hstore ADD TEXT SEARCH TEMPLATE public.removed_template;
ALTER EXTENSION cube ADD TEXT SEARCH DICTIONARY public.removed_dictionary;
DROP EXTENSION hstore CASCADE;
ALTER EXTENSION lo ADD TEXT SEARCH TEMPLATE public.existing;
CREATE TEXT SEARCH DICTIONARY public.external_dictionary (TEMPLATE = public.existing);

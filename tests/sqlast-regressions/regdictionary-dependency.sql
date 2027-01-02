CREATE SCHEMA dictionary_source;
CREATE FUNCTION public.lexize(internal, internal, internal, internal)
  RETURNS internal AS 'callback_fixture' LANGUAGE C;
CREATE TEXT SEARCH TEMPLATE public.dictionary_template (LEXIZE = public.lexize);
CREATE TEXT SEARCH DICTIONARY dictionary_source.sample (TEMPLATE = public.dictionary_template);
ALTER EXTENSION lo ADD TEXT SEARCH DICTIONARY dictionary_source.sample;
CREATE VIEW public.dictionary_view AS SELECT 'dictionary_source.sample'::regdictionary AS d;
ALTER SCHEMA dictionary_source RENAME TO dictionary_moved;
CREATE SCHEMA dictionary_source;
CREATE TEXT SEARCH DICTIONARY dictionary_source.sample (TEMPLATE = public.dictionary_template);

CREATE FUNCTION public.parser_start(internal, int4)
  RETURNS internal AS 'prsd_start' LANGUAGE internal;
CREATE FUNCTION public.parser_start(internal, int8)
  RETURNS internal AS 'prsd_start' LANGUAGE internal;
CREATE FUNCTION public.parser_token(internal, internal, internal)
  RETURNS internal AS 'prsd_nexttoken' LANGUAGE internal;
CREATE FUNCTION public.parser_end(internal)
  RETURNS void AS 'prsd_end' LANGUAGE internal;
CREATE FUNCTION public.parser_types(internal)
  RETURNS internal AS 'prsd_lextype' LANGUAGE internal;
CREATE FUNCTION public.parser_headline(internal, internal, tsquery)
  RETURNS internal AS 'prsd_headline' LANGUAGE internal;
CREATE TEXT SEARCH PARSER public.existing
  (START = parser_start, GETTOKEN = parser_token, END = parser_end, LEXTYPES = parser_types,
   HEADLINE = parser_headline);

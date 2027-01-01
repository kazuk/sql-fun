CREATE SCHEMA "Extension, Data";
CREATE TABLE public.chunk (other text);
SET search_path TO "Extension, Data", public;
CREATE TABLE chunk (n integer NOT NULL);
CREATE VIEW initial_view AS SELECT n FROM chunk;
RESET search_path;
REVOKE SELECT ON "Extension, Data".chunk FROM PUBLIC;
ALTER SCHEMA "Extension, Data" RENAME TO extension_internal;
CREATE VIEW public.extension_view AS SELECT n FROM extension_internal.chunk;

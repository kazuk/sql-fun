CREATE SCHEMA move_source;
CREATE SCHEMA "Move Destination";
CREATE FUNCTION move_source.probe() RETURNS integer LANGUAGE sql AS 'SELECT 1';
CREATE FUNCTION move_source.probe(text) RETURNS text LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION "Move Destination".probe(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION move_source.unique_probe() RETURNS integer LANGUAGE sql AS 'SELECT 2';

ALTER FUNCTION move_source.probe() SET SCHEMA "Move Destination";
ALTER FUNCTION move_source.unique_probe SET SCHEMA "Move Destination";
CREATE VIEW public.moved_result AS SELECT "Move Destination".unique_probe() AS value;

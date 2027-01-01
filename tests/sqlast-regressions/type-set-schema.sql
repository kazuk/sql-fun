CREATE SCHEMA move_source;
CREATE SCHEMA "Move.Destination";
CREATE TYPE move_source.shade AS ENUM ('blue');
CREATE TYPE move_source._shade AS ENUM ('reserved');
CREATE TYPE move_source.pair AS (shade move_source.shade);
CREATE DOMAIN move_source.label AS move_source.shade;
CREATE TYPE move_source.base_value;
CREATE FUNCTION move_source.base_value_in(cstring) RETURNS move_source.base_value
  LANGUAGE internal IMMUTABLE STRICT AS 'int4in';
CREATE FUNCTION move_source.base_value_out(move_source.base_value) RETURNS cstring
  LANGUAGE internal IMMUTABLE STRICT AS 'int4out';
CREATE TYPE move_source.base_value (
  INPUT = move_source.base_value_in, OUTPUT = move_source.base_value_out,
  INTERNALLENGTH = 4, PASSEDBYVALUE, ALIGNMENT = int4
);
CREATE TYPE move_source.shell;
CREATE TABLE move_source.items (
  shade move_source.shade,
  shades move_source.shade[],
  pair move_source.pair,
  label move_source.label,
  base_value move_source.base_value
);
CREATE FUNCTION move_source.echo_shade(move_source.shade) RETURNS move_source.shade
  LANGUAGE sql IMMUTABLE AS 'SELECT $1';
ALTER TYPE move_source.shade SET SCHEMA "Move.Destination";
ALTER TYPE move_source.pair SET SCHEMA "Move.Destination";
ALTER TYPE move_source.label SET SCHEMA "Move.Destination";
ALTER TYPE move_source.base_value SET SCHEMA "Move.Destination";
CREATE TYPE move_source.shade AS ENUM ('replacement');
CREATE TYPE move_source.retired AS ENUM ('retired');
ALTER TYPE move_source.retired SET SCHEMA "Move.Destination";
CREATE TYPE move_source.blocked AS ENUM ('source');
CREATE TYPE "Move.Destination"._blocked AS ENUM ('occupied');
CREATE TYPE move_source._paired AS ENUM ('source');
CREATE TYPE "Move.Destination".paired AS ENUM ('target');

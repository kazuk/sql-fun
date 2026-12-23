CREATE FUNCTION type_pair(regtype, regtype, text DEFAULT NULL) RETURNS regtype
  LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION relation_id(regclass) RETURNS regclass LANGUAGE sql AS 'SELECT $1';
CREATE TYPE paint AS ENUM ('red');
CREATE FUNCTION paint_id(paint) RETURNS paint LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION choose_paint(paint) RETURNS paint LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION choose_paint(text) RETURNS text LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION choose_type(regtype) RETURNS regtype LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION choose_type(text) RETURNS text LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION choose_type(regtype, integer) RETURNS regtype LANGUAGE sql AS 'SELECT $1';
CREATE FUNCTION choose_type(text, bigint) RETURNS text LANGUAGE sql AS 'SELECT $1';

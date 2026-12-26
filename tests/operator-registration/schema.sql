CREATE SCHEMA z;
CREATE TYPE z.grade AS ENUM ('a', 'b');
CREATE FUNCTION z.same_grade(z.grade, z.grade) RETURNS boolean
LANGUAGE SQL AS 'SELECT $1 = $2';
CREATE OPERATOR z.=== (LEFTARG = z.grade, RIGHTARG = z.grade, FUNCTION = z.same_grade);

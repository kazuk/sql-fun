CREATE SCHEMA columnar;
CREATE TABLE columnar.items(id integer NOT NULL);
ALTER SCHEMA columnar RENAME TO columnar_internal;
CREATE SCHEMA columnar;

CREATE SCHEMA columnar;
CREATE TABLE columnar.items(id integer NOT NULL);
CREATE UNIQUE INDEX items_ix ON columnar.items(id);
CREATE COLLATION columnar.c (locale = 'C');
ALTER SCHEMA columnar RENAME TO stage;
ALTER SCHEMA stage RENAME TO columnar_internal;
CREATE SCHEMA columnar;

CREATE ACCESS METHOD project_index TYPE INDEX HANDLER declared_handler;
CREATE OPERATOR FAMILY project_family USING btree;
CREATE OPERATOR CLASS project_ops FOR TYPE integer USING btree FAMILY project_family AS
    OPERATOR 3 =,
    FUNCTION 1 pg_catalog.btint4cmp(integer, integer);
CREATE OPERATOR FAMILY indexed_family USING btree;
CREATE OPERATOR CLASS indexed_ops FOR TYPE integer USING btree FAMILY indexed_family AS
    OPERATOR 1 < (integer, integer),
    FUNCTION 1 pg_catalog.btint4cmp(integer, integer);
CREATE TABLE indexed_items (id integer);
CREATE INDEX indexed_items_ix ON indexed_items (id indexed_ops);
CREATE TYPE mood AS ENUM ('a', 'b');
CREATE FUNCTION cmp(mood, mood) RETURNS integer LANGUAGE SQL IMMUTABLE AS 'SELECT enum_cmp($1,$2)';
CREATE OPERATOR FAMILY implicit_family USING btree;
CREATE OPERATOR CLASS mood_ops DEFAULT FOR TYPE mood USING btree FAMILY implicit_family AS
    FUNCTION 1 cmp(mood, mood);
CREATE TABLE implicit_t (i mood CONSTRAINT implicit_pk PRIMARY KEY, j mood CONSTRAINT implicit_uq UNIQUE);
CREATE SCHEMA class_source;
CREATE OPERATOR CLASS class_source.renamed_ops FOR TYPE integer USING btree AS
    OPERATOR 3 = (integer, integer),
    FUNCTION 1 pg_catalog.btint4cmp(integer, integer);
CREATE INDEX renamed_class_ix ON indexed_items (id class_source.renamed_ops);
ALTER SCHEMA class_source RENAME TO class_destination;

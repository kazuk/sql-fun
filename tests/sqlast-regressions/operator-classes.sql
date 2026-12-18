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

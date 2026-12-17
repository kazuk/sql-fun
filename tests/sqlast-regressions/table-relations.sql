CREATE ACCESS METHOD part_store TYPE TABLE HANDLER part_handler;
CREATE TABLE option_row(id integer) USING part_store WITH (fillfactor=3);
CREATE TABLE root_row(id integer NOT NULL CHECK (id > 0));
CREATE TABLE inherited_row(title text) INHERITS (root_row);
CREATE TABLE by_id(id integer NOT NULL, title text) PARTITION BY RANGE (id) USING heap;
CREATE TABLE range_child PARTITION OF by_id FOR VALUES FROM (1 + 1) TO (MAXVALUE);
CREATE TYPE row_shape AS (id integer, title text);
CREATE TABLE typed_row OF row_shape (id WITH OPTIONS NOT NULL);

CREATE ACCESS METHOD part_store TYPE TABLE HANDLER part_handler;
CREATE TABLE option_row(id integer) USING part_store WITH (fillfactor=3);
CREATE TABLE root_row(id integer NOT NULL CHECK (id > 0));
CREATE TABLE inherited_row(title text) INHERITS (root_row);
CREATE TABLE by_id(id integer NOT NULL, title text) PARTITION BY RANGE (id) USING heap;
CREATE TABLE range_child PARTITION OF by_id FOR VALUES FROM (1 + 1) TO (MAXVALUE);
CREATE TYPE row_shape AS (id integer, title text);
CREATE TABLE typed_row OF row_shape (id WITH OPTIONS NOT NULL);
CREATE TABLE association_parent(id integer);
CREATE TABLE association_child(id integer, title text);
CREATE TABLE text_parent(a text);
CREATE TABLE default_child(a text COLLATE pg_catalog."default");
CREATE TABLE c_child(a text COLLATE pg_catalog."C");
CREATE TYPE text_shape AS (a text);
CREATE FUNCTION public.capture_rows() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NULL; END';
CREATE TABLE row_child(id integer);
CREATE TABLE statement_child(id integer);
CREATE TRIGGER row_capture AFTER INSERT ON row_child
  REFERENCING NEW TABLE AS inserted FOR EACH ROW EXECUTE FUNCTION public.capture_rows();
CREATE TRIGGER statement_capture AFTER INSERT ON statement_child
  REFERENCING NEW TABLE AS inserted FOR EACH STATEMENT EXECUTE FUNCTION public.capture_rows();
CREATE DOMAIN collated_text AS text COLLATE pg_catalog."C";
CREATE TABLE domain_parent(a collated_text);
CREATE TABLE domain_child(a collated_text COLLATE pg_catalog."C");

CREATE TABLESPACE archive LOCATION '/catalog-fixture';
CREATE TABLESPACE destination LOCATION '/catalog-fixture';
CREATE TABLE records (id integer) TABLESPACE archive;
CREATE INDEX records_index ON records (id) TABLESPACE archive;
CREATE MATERIALIZED VIEW archive_view AS SELECT 1 AS id;

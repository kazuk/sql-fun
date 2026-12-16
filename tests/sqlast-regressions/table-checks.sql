CREATE DOMAIN check_flag AS boolean;
CREATE TABLE check_existing(a integer, b integer, CONSTRAINT existing CHECK(a < b));
CREATE TABLE check_parent(id integer PRIMARY KEY);
CREATE INDEX check_existing_index ON check_existing(a);
CREATE INDEX check_parent_pkey_explicit ON check_parent(id);
CREATE TABLE forward_generated (g int GENERATED ALWAYS AS (id + 1) STORED, id int);

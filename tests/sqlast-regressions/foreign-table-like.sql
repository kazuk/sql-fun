CREATE FOREIGN DATA WRAPPER wrapper;
CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
CREATE TABLE parent (id integer NOT NULL);
CREATE FOREIGN TABLE remote_data (title text) INHERITS (parent) SERVER srv;
CREATE FOREIGN TABLE copied (prefix text, LIKE parent INCLUDING ALL, suffix bigint) SERVER srv;
CREATE TABLE inherited (id integer DEFAULT 1, label text);
CREATE TABLE template (id integer NOT NULL DEFAULT 2, extra bigint);
CREATE FOREIGN TABLE combined (prefix text, LIKE template INCLUDING DEFAULTS) INHERITS (inherited) SERVER srv;

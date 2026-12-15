CREATE FOREIGN DATA WRAPPER wrapper;
CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
CREATE TABLE parent (id integer NOT NULL);
CREATE FOREIGN TABLE remote_data (title text) INHERITS (parent) SERVER srv;
CREATE TABLE p(i int CONSTRAINT positive CHECK (i > 0));
CREATE TABLE q(i int CONSTRAINT positive CHECK (i > 0));
CREATE TABLE incompatible(i int CONSTRAINT positive CHECK (i > 1));
CREATE FOREIGN TABLE merged () INHERITS (p, q) SERVER srv;

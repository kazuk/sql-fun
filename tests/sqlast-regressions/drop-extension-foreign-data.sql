CREATE FOREIGN DATA WRAPPER "Project.Wrapper";
CREATE SERVER "Project.Server" FOREIGN DATA WRAPPER "Project.Wrapper";
ALTER EXTENSION lo ADD FOREIGN DATA WRAPPER "Project.Wrapper";
ALTER EXTENSION hstore ADD SERVER "Project.Server";
CREATE TABLE remote_data (i int);
CREATE SCHEMA remote_schema;
CREATE FOREIGN TABLE remote_schema.remote_data (i int) SERVER "Project.Server";
ALTER EXTENSION hstore ADD FOREIGN TABLE remote_schema.remote_data;
DROP EXTENSION lo CASCADE;

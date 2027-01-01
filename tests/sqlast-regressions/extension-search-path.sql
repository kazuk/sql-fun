SET search_path TO future_schema, public;
CREATE TABLE before_creation (n integer NOT NULL);
CREATE SCHEMA future_schema;
CREATE VIEW project_view AS
  SELECT before_creation.n
  FROM public.before_creation CROSS JOIN extension_view;
SET search_path TO future_schema;

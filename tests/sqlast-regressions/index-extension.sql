CREATE EXTENSION index_bundle;
CREATE EXTENSION index_constraint_bundle;
CREATE TABLE extension_index_items (id integer CONSTRAINT extension_index_items_pkey PRIMARY KEY);
CREATE INDEX extension_index_extra ON extension_index_items (id);
ALTER INDEX extension_index_items_pkey DEPENDS ON EXTENSION index_constraint_bundle;

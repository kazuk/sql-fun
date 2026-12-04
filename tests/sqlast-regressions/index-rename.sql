CREATE TABLE rename_items (id integer CONSTRAINT rename_items_key PRIMARY KEY);
CREATE TABLE rename_occupied (id integer);
CREATE INDEX rename_extra ON rename_items (id) WITH (fillfactor = 85);
ALTER INDEX public.rename_extra RENAME TO "Renamed.Extra";
ALTER INDEX rename_items_key RENAME TO rename_items_pk;
CREATE SCHEMA rename_other;
CREATE TABLE rename_other.items (id integer);
CREATE INDEX "Renamed.Extra" ON rename_other.items (id);

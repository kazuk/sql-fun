CREATE SCHEMA rename_source;
CREATE TABLE rename_source.items (id serial);
CREATE TABLE rename_source.occupied (id integer);
ALTER SEQUENCE rename_source.items_id_seq RENAME TO "Item.Sequence";

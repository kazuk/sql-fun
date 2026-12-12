CREATE SCHEMA move_source;
CREATE SCHEMA "Move.Destination";
CREATE SEQUENCE move_source."Item.Sequence";
CREATE SEQUENCE move_source.occupied;
CREATE TABLE "Move.Destination".occupied (id integer);
CREATE TABLE move_source.items (id serial);
CREATE SEQUENCE move_source.explicit_owner OWNED BY move_source.items.id;
CREATE TABLE move_source.consumer (
  id bigint DEFAULT nextval('move_source."Item.Sequence"'::regclass)
);
ALTER SEQUENCE move_source."Item.Sequence" SET SCHEMA "Move.Destination";

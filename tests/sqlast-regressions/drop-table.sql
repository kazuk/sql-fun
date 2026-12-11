CREATE TABLE public.drop_table_removed(id serial PRIMARY KEY);
CREATE VIEW public.drop_table_removed_view AS SELECT id FROM public.drop_table_removed;
DROP TABLE public.drop_table_removed CASCADE;

CREATE TABLE public.drop_table_reused(old_column serial);
DROP TABLE public.drop_table_reused;
CREATE TABLE public.drop_table_reused(value text NOT NULL);

CREATE TABLE public.drop_table_retained(id integer);
CREATE VIEW public.drop_table_retained_view AS SELECT id FROM public.drop_table_retained;

CREATE TABLE public.drop_table_row(id integer);
CREATE TABLE public.drop_table_row_consumer(
    retained integer NOT NULL,
    scalar_value public.drop_table_row,
    array_value public.drop_table_row[],
    tail text
);
CREATE TABLE public.drop_table_nested_consumer(value public.drop_table_row_consumer);
CREATE VIEW public.drop_table_column_view AS
    SELECT array_value FROM public.drop_table_row_consumer;
DROP TABLE public.drop_table_row CASCADE;

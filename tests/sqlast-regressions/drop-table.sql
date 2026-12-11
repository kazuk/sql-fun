CREATE TABLE public.drop_table_removed(id serial PRIMARY KEY);
CREATE VIEW public.drop_table_removed_view AS SELECT id FROM public.drop_table_removed;
DROP TABLE public.drop_table_removed CASCADE;

CREATE TABLE public.drop_table_reused(old_column serial);
DROP TABLE public.drop_table_reused;
CREATE TABLE public.drop_table_reused(value text NOT NULL);

CREATE TABLE public.drop_table_retained(id integer);
CREATE VIEW public.drop_table_retained_view AS SELECT id FROM public.drop_table_retained;

CREATE TABLE public.drop_table_row(id integer);
CREATE TABLE public.drop_table_array_consumer(value public.drop_table_row[], retained integer);
DROP TABLE public.drop_table_row CASCADE;

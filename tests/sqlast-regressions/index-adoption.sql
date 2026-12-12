CREATE TABLE adopt_items (id integer, payload integer);
CREATE UNIQUE INDEX adopt_original ON adopt_items (id) INCLUDE (payload);
CREATE SCHEMA adopt_other;
CREATE TABLE adopt_other.items (id integer);
CREATE UNIQUE INDEX adopt_original ON adopt_other.items (id);
ALTER TABLE public.adopt_items ADD CONSTRAINT adopt_pk PRIMARY KEY USING INDEX adopt_original;

CREATE TABLE adopt_unique (id integer);
CREATE UNIQUE INDEX adopt_unowned ON adopt_unique (id);
ALTER TABLE adopt_unique ADD UNIQUE USING INDEX adopt_unowned;

CREATE TABLE adopt_candidates (id integer, label text, CONSTRAINT adopt_taken CHECK (TRUE));
CREATE INDEX adopt_nonunique ON adopt_candidates (id);
CREATE UNIQUE INDEX adopt_candidate ON adopt_candidates (id);
CREATE UNIQUE INDEX adopt_repeated ON adopt_candidates (id, id);
CREATE UNIQUE INDEX adopt_parenthesized ON adopt_candidates ((id) int4_ops);
CREATE UNIQUE INDEX adopt_expr ON adopt_candidates ((id + 1));
CREATE UNIQUE INDEX adopt_partial ON adopt_candidates (id) WHERE id > 0;
CREATE UNIQUE INDEX adopt_sort ON adopt_candidates (id NULLS FIRST);
CREATE UNIQUE INDEX adopt_pattern ON adopt_candidates (label text_pattern_ops);
CREATE UNIQUE INDEX adopt_collation ON adopt_candidates (label COLLATE "C");
CREATE UNIQUE INDEX adopt_default ON adopt_candidates (label COLLATE pg_catalog."default" text_ops ASC NULLS LAST);
CREATE UNIQUE INDEX adopt_nulls_not_distinct ON adopt_candidates (id) NULLS NOT DISTINCT;
CREATE UNIQUE INDEX adopt_second ON adopt_items (id);
CREATE TABLE adopt_partitioned (id integer) PARTITION BY RANGE (id);
CREATE UNIQUE INDEX adopt_partitioned_idx ON adopt_partitioned (id);

CREATE DOMAIN adopt_text AS text COLLATE "C";
CREATE TABLE adopt_domains (label adopt_text);
CREATE UNIQUE INDEX adopt_domain_default ON adopt_domains (label COLLATE "C");
CREATE UNIQUE INDEX adopt_domain_override ON adopt_domains (label COLLATE pg_catalog."default");

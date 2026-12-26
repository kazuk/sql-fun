CREATE TABLE constraint_parent (id integer CONSTRAINT parent_pk PRIMARY KEY);
CREATE TABLE constraint_child (
    id integer CONSTRAINT inline_fk REFERENCES constraint_parent(id),
    CONSTRAINT child_fk FOREIGN KEY (id) REFERENCES constraint_parent(id),
    CONSTRAINT child_check CHECK (id >= 0),
    CONSTRAINT child_unique UNIQUE (id)
);
ALTER TABLE constraint_child ADD CONSTRAINT pending_check CHECK (id < 100) NOT VALID;

CREATE TABLE constraint_replacement(id integer, CONSTRAINT replace_check CHECK (id > 0));
ALTER TABLE constraint_replacement
    ADD CONSTRAINT replace_check CHECK (id > 1) NOT VALID,
    VALIDATE CONSTRAINT replace_check,
    DROP CONSTRAINT replace_check;
ALTER TABLE constraint_replacement DROP CONSTRAINT replace_check;

CREATE TABLE owned_index_parent (
    id integer CONSTRAINT owned_inline_pk PRIMARY KEY,
    code integer,
    CONSTRAINT owned_table_unique UNIQUE (code)
);
CREATE UNIQUE INDEX independent_parent_ix ON owned_index_parent (id);
ALTER TABLE owned_index_parent RENAME TO owned_index_renamed;
ALTER TABLE owned_index_renamed DROP CONSTRAINT owned_inline_pk RESTRICT;
ALTER TABLE owned_index_renamed DROP CONSTRAINT owned_table_unique CASCADE;
ALTER TABLE owned_index_renamed ADD CONSTRAINT owned_added_unique UNIQUE (code);
ALTER TABLE owned_index_renamed
    DROP CONSTRAINT owned_added_unique,
    ADD CONSTRAINT owned_added_unique UNIQUE (id);
ALTER TABLE owned_index_renamed DROP CONSTRAINT owned_added_unique;
ALTER TABLE owned_index_renamed ADD COLUMN extra integer CONSTRAINT owned_added_column UNIQUE;
ALTER TABLE owned_index_renamed DROP CONSTRAINT owned_added_column;

CREATE SCHEMA fk_dependency;
CREATE TABLE fk_parent (id integer);
CREATE UNIQUE INDEX fk_alternative ON fk_parent (id);
CREATE TABLE fk_dependency.child (
    id integer,
    CONSTRAINT fk_explicit FOREIGN KEY (id) REFERENCES public.fk_parent(id),
    CONSTRAINT fk_unrelated CHECK (id >= 0)
);
ALTER TABLE fk_parent ADD CONSTRAINT fk_parent_pk PRIMARY KEY (id);
ALTER TABLE fk_dependency.child
    ADD COLUMN parent_id integer CONSTRAINT fk_implicit REFERENCES public.fk_parent;
ALTER TABLE fk_parent DROP CONSTRAINT fk_parent_pk CASCADE;

CREATE TABLE fk_ambiguity_parent (id integer CONSTRAINT z_fk_ambiguity_pk PRIMARY KEY);
CREATE UNIQUE INDEX a_fk_ambiguity_alternative ON fk_ambiguity_parent (id);

CREATE TABLE fk_self (
    id integer CONSTRAINT fk_self_pk PRIMARY KEY,
    parent_id integer CONSTRAINT fk_self_ref REFERENCES fk_self
);
ALTER TABLE fk_self DROP CONSTRAINT fk_self_pk CASCADE, ADD COLUMN retained integer;

CREATE TABLE fk_review_parent (
    id integer CONSTRAINT fk_review_pk PRIMARY KEY DEFERRABLE,
    payload integer CONSTRAINT fk_review_unique UNIQUE DEFERRABLE
);
CREATE UNIQUE INDEX fk_review_partial ON fk_review_parent (id) WHERE payload IS NOT NULL;
CREATE UNIQUE INDEX fk_review_expr ON fk_review_parent ((id IS NULL));
CREATE UNIQUE INDEX fk_review_include ON fk_review_parent (id) INCLUDE (payload);

CREATE TABLE fk_nonunique_parent (id integer);

CREATE TABLE unnamed_parent (id integer PRIMARY KEY);
CREATE UNIQUE INDEX independent_key ON unnamed_parent (id);
CREATE TABLE equivalent_keys (id integer UNIQUE, CONSTRAINT same_key UNIQUE (id));
CREATE TABLE added_parent (id integer);
ALTER TABLE added_parent ADD UNIQUE (id);
CREATE UNIQUE INDEX independent_added ON added_parent (id);

CREATE TABLE rename_parent(i integer CONSTRAINT original_pk PRIMARY KEY);
CREATE TABLE rename_tree(i integer,
    CONSTRAINT positive CHECK (i > 0)) PARTITION BY RANGE (i);
CREATE TABLE rename_part PARTITION OF rename_tree DEFAULT;
ALTER TABLE rename_tree RENAME CONSTRAINT positive TO inherited_check;
ALTER TABLE rename_parent RENAME CONSTRAINT original_pk TO renamed_pk;
ALTER INDEX renamed_pk RENAME TO final_pk;
CREATE TABLE rename_child(i integer CONSTRAINT original_fk REFERENCES rename_parent);
ALTER TABLE rename_child RENAME CONSTRAINT original_fk TO "New FK";
ALTER TABLE rename_child ADD CONSTRAINT original_fk FOREIGN KEY (i) REFERENCES rename_parent;
CREATE TABLE check_root(i integer, CONSTRAINT before_change CHECK (i > 0));
CREATE TABLE check_leaf(CONSTRAINT occupied CHECK (i < 100)) INHERITS (check_root);
ALTER TABLE check_root RENAME CONSTRAINT before_change TO after_change;

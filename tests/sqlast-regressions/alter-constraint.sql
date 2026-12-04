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

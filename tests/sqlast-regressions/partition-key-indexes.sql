CREATE TABLE parent (
    id integer CONSTRAINT parent_pk PRIMARY KEY,
    code integer,
    CONSTRAINT parent_unique UNIQUE (id, code)
) PARTITION BY RANGE (id);
CREATE TABLE child PARTITION OF parent DEFAULT;
CREATE TABLE before_rename (
    id integer REFERENCES parent,
    code integer,
    FOREIGN KEY (id, code) REFERENCES parent (id, code)
);
ALTER TABLE parent RENAME CONSTRAINT parent_pk TO renamed_pk;
ALTER INDEX parent_unique RENAME TO renamed_unique;
CREATE TABLE after_rename (
    id integer REFERENCES parent,
    code integer,
    FOREIGN KEY (id, code) REFERENCES parent (id, code)
);
CREATE TABLE review_p (id integer PRIMARY KEY) PARTITION BY RANGE (id);
CREATE TABLE reserved_pkey (id integer);

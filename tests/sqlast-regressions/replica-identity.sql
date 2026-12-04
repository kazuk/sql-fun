CREATE TABLE identity_items (id integer NOT NULL, payload integer,
    CONSTRAINT identity_deferred UNIQUE (id) DEFERRABLE);
CREATE UNIQUE INDEX identity_key ON identity_items ((id)) INCLUDE (payload);
CREATE UNIQUE INDEX identity_nullable ON identity_items (payload);
CREATE UNIQUE INDEX identity_partial ON identity_items (id) WHERE id > 0;
CREATE UNIQUE INDEX identity_expression ON identity_items ((id + 1));
CREATE INDEX identity_nonunique ON identity_items (id);
CREATE TABLE other_identity_items (id integer CONSTRAINT identity_wrong_table PRIMARY KEY);
ALTER TABLE identity_items REPLICA IDENTITY USING INDEX identity_key;
ALTER TABLE identity_items REPLICA IDENTITY FULL;
ALTER TABLE identity_items REPLICA IDENTITY NOTHING;
ALTER TABLE identity_items REPLICA IDENTITY DEFAULT;
ALTER TABLE identity_items REPLICA IDENTITY USING INDEX identity_key;

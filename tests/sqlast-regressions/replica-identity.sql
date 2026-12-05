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
CREATE MATERIALIZED VIEW identity_summary AS
    SELECT id, payload FROM identity_items;
CREATE UNIQUE INDEX identity_summary_key ON identity_summary (id);
CREATE UNIQUE INDEX identity_summary_expression ON identity_summary ((id + 1));
CREATE UNIQUE INDEX identity_summary_partial ON identity_summary (id) WHERE id > 0;
CREATE INDEX identity_summary_nonunique ON identity_summary (id);
ALTER MATERIALIZED VIEW identity_summary REPLICA IDENTITY FULL;
ALTER TABLE identity_summary REPLICA IDENTITY NOTHING;
ALTER MATERIALIZED VIEW identity_summary REPLICA IDENTITY DEFAULT;

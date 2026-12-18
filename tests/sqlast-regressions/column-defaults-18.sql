CREATE TABLE default_items (a integer, v integer GENERATED ALWAYS AS (a + 1) VIRTUAL);

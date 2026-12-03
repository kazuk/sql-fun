CREATE TABLE constraint_validated(id integer);
ALTER TABLE constraint_validated ADD CONSTRAINT id_required NOT NULL id NOT VALID;
ALTER TABLE constraint_validated VALIDATE CONSTRAINT id_required;

CREATE TABLE constraint_dropped(id integer CONSTRAINT id_required NOT NULL);
ALTER TABLE constraint_dropped DROP CONSTRAINT id_required;

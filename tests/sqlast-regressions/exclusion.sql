CREATE TABLE booking (period int4range, active boolean, CONSTRAINT no_overlap EXCLUDE USING gist (period WITH &&) WHERE (active));

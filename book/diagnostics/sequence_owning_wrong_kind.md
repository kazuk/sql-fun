# sequence_owning_wrong_kind

Code: `sequence_owning_wrong_kind`. Severity: Error.

CREATE SEQUENCE or ALTER SEQUENCE resolved its OWNED BY target to a relation
that cannot own a sequence, such as a materialized view. Specify a column
of an eligible table or ordinary view in the sequence's schema.

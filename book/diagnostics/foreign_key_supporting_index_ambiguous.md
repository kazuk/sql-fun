# foreign_key_supporting_index_ambiguous

Code: `foreign_key_supporting_index_ambiguous`. Severity: Warning.

More than one index can support a PostgreSQL foreign key with an explicit
referenced column list. PostgreSQL instances with different migration or index
creation histories can bind the same declaration to different indexes. This
can change whether a later RESTRICT drop fails or a CASCADE drop removes the
foreign key.

sql-fun selects the earliest eligible index created by the supplied schema
DDL and keeps that binding for subsequent dependency checks.

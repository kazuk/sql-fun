# foreign_key_supporting_index_ambiguous

Code: `foreign_key_supporting_index_ambiguous`. Severity: Warning.

More than one index can support a PostgreSQL foreign key with an explicit
referenced column list. PostgreSQL instances with different migration or index
creation histories can bind the same declaration to different indexes. This
can change whether a later RESTRICT drop fails or a CASCADE drop removes the
foreign key.

Analysis continues with one deterministically selected index and uses that
binding for subsequent dependency propagation.

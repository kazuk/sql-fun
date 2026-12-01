# long_identifier

Code: `long_identifier`. Severity: Warning.

A newly assigned PostgreSQL identifier exceeds the byte limit selected in the
[project lint configuration](../analysis-configuration.md#postgresql-identifier-length).
The measurement uses the decoded name, so spelling with quotes, doubled quotes
or Unicode escapes does not inflate the count. References to existing names
do not trigger this warning. Analysis proceeds with the normal name and
catalog behavior.

Standard PostgreSQL builds normally allow 63 bytes of identifier data. The
actual limit depends on the PostgreSQL build. The lint's default of 58 bytes
leaves five bytes for a suffix such as `_pkey` on standard builds. A budget
around 55–58 bytes can leave room for generated names. Longer suffixes such as
`_<column>_seq` can still cause shortening, depending on the names involved.

The current rule does not report explicitly named `CREATE INDEX` indexes,
aliases on `VALUES` derived tables, or output names introduced by recursive
CTE `SEARCH ... SET`. These attribution gaps are tracked in
[#1356](https://github.com/kazuk/sql-fun/issues/1356).

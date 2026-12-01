# long_identifier

Code: `long_identifier`. Severity: Warning.

A newly assigned PostgreSQL identifier exceeds the byte limit selected in the
[project lint configuration](../analysis-configuration.md#postgresql-identifier-length).
The rule measures the decoded identifier returned by the bundled parser. The
parser can shorten long names at a UTF-8 character boundary, so a name can fall
at or below the configured limit after parsing and escape detection. This can
also affect SQL targeting a PostgreSQL build with a larger identifier capacity.
The warning reports the parsed length. It applies to new names and leaves
references and catalog behavior unchanged. Configure a limit below 63 bytes.

Standard PostgreSQL builds normally allow 63 bytes of identifier data. The
actual limit depends on the PostgreSQL build. The lint's default of 58 bytes
leaves five bytes for a suffix such as `_pkey` on standard builds. A budget
around 55–58 bytes can leave room for generated names. Longer suffixes such as
`_<column>_seq` can still cause shortening, depending on the names involved.

The rule currently omits the output name introduced by recursive CTE
`SEARCH ... SET`. See [#1356](https://github.com/kazuk/sql-fun/issues/1356).

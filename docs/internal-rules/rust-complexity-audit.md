# Rust function complexity audit

The [Rust complexity audit workflow][workflow] examines a committed snapshot
every Monday at 06:23 UTC. It reports up to 30 functions and methods, ordered
by descending cognitive complexity and then descending cyclomatic complexity.
Logical lines of code (LLOC) give reviewers size context. Ties are ordered by
repository path and function identity.

To run it manually, select **Actions → Rust complexity audit → Run workflow**.
Select `main` and leave **Create an audit issue from this report** unchecked to
inspect the report in the run summary. Check that input to create an issue
when candidates exist. Each publishing run creates its own issue.

The scan includes tracked Rust sources, including dedicated test files and
inline test scopes. It excludes the generated syntax definitions and the
two vendored SQLite parser sources. It measures syntax the parser can see
before macro expansion. The workflow follows the upstream default branch of
[rust-code-analysis][analyzer] and records its actual commit and the analyzed
sql-fun commit. If the Rust parser rejects a file, the audit omits that file
from the ranking and lists its path and diagnostics in the issue and run
summary. Each run tries the file again. Infrastructure and extraction failures
stop publication.

The report uses the analyzer's cognitive and cyclomatic sums and LLOC.
An enclosing function can include contributions from nested functions and
closures. Named nested functions can also have their own rows. Closures
have no standalone rows. Upstream updates can change scores and rankings.

Use the list to find maintenance candidates. Review whether each change
improves the focus of the implementation and its tests while preserving
required behavior, including SQL syntax handling and semantic validation.

To record a justified exception, copy the full **Function identity** from the
report into [.github/rust-complexity-allowlist.txt][allowlist], one key per line
without Markdown backticks. The key includes the source path and lexical
scope. The exception remains effective until the key is removed or the
function's identity changes.

[workflow]: ../../.github/workflows/rust-complexity-audit.yml
[analyzer]: https://github.com/mozilla/rust-code-analysis
[allowlist]: ../../.github/rust-complexity-allowlist.txt

---
name: implement-unit-test
description: |
  Implement Rust unit tests for a specified source file.
  Use when the user provides coverage-driven target files.
---

# Implement unit tests

Inspect the coverage-driven source target and add meaningful missing unit tests.

## Required parameters

The user must provide parameters in one line:

- `source=<path>`

## Missing parameters

- If `source` is missing, ask only for `source` and proceed.

## Procedure

1. Open `source`. Identify its functions, implementation blocks, and the
   behavior each owns. Trace callers or shared operations when needed to find
   the implementation responsible for a behavior, rather than assuming the
   entry point owns it.
2. Examine the available coverage evidence for the selected source and inspect
   existing tests and their assertions. For each meaningful contract, consider
   normal behavior, invariants, and boundary cases. Identify missing focused
   unit assertions, including gaps concealed by broad tests. Coverage is an
   important measure, but execution alone does not establish assertion
   correctness. If no meaningful unit contract is missing, report the contracts
   and evidence inspected; high aggregate coverage alone is not sufficient.
3. Select an authorized missing contract and choose inputs, expected results,
   and the smallest context that can verify it. Call the responsible unit
   directly and assert its result directly when sufficient. Inspect existing
   helpers before reusing them; an existing helper's broader setup or documented
   cost does not justify using it when a smaller context suffices.
4. If a unit is difficult to test independently, trace its dependencies and
   responsibilities to identify what requires the broad setup. Consider whether
   ordinary responsibility separation can make the contract testable. Do not
   add public APIs, mocks, or abstractions solely for testability. Keep changes
   within the authorized scope; follow the unplanned-problem rules in
   `AGENTS.md` if a separate change is needed.
5. Implement the focused tests following the rules below. Respect the test
   execution budget and scope rules in `AGENTS.md`. Use SQL regression fixtures
   and Scrut for their respective observable integration contracts; distinct
   contracts can justify coverage at multiple layers.
6. For every new or modified unit test case, perform the individual coverage
   measurement below. Investigate excessive execution outside its intended unit,
   improve it within the authorized scope, and remeasure. Report unresolved
   limitations.
7. If any changes were made, run `check-test-flow` separately to verify them.
   Address failures and rerun until it passes, following the repository's scope
   and timeout rules. Report the tests and any remaining verification gaps.

## Execution rules

- If a struct or enum inherent `impl` block contains multiple functions, split
  it into per-function `impl` blocks. This creates insertion points for adjacent
  tests and makes missing tests visible. Adjacency also helps keep tests with
  their implementation during refactoring. For example:

  ```rust
  impl SomeWhat {
    fn a() { ... }
    fn b() { ... }
    fn c() { ... }
  }
  ```

  becomes:

  ```rust
  impl SomeWhat {
    fn a() { ... }
  }
  impl SomeWhat {
    fn b() { ... }
  }
  impl SomeWhat {
    fn c() { ... }
  }
  ```

  Preserve trait impls as described in
  `docs/internal-rules/rust-coding-guideline.md#test-placement`.
- Place tests immediately after the implementation block or function they
  verify, as required by the test-placement guideline. Embedded `src/` tests
  are unit tests; genuine Rust interaction tests belong in crate-root `tests/`.
- Inspect existing crate-root `test_helpers` for reusable setup. Reuse helpers
  only when they provide an appropriate minimal scope. Small one-off setup
  statements can remain in the test.
- When reusable helper functions or types are needed, place them in the
  crate-root `test_helpers` module or its descendants. If the module does not
  exist, create it and register it in the relevant crate root, for example in
  `src/lib.rs`:

  ```rust
  #[cfg(test)]
  mod test_helpers;
  ```

  Same-crate unit tests can use `crate::test_helpers`; expose shared helper
  functions and types as `pub(crate)` where needed. Integration tests under
  `tests/` compile as separate crates and cannot use the library's `#[cfg(test)]`
  helpers.
- Keep helpers generic and parameterized. For example, use builders, parsers,
  or assertion helpers such as `fn make_*(...params...)`,
  `fn parse_*(input: &str)`, or `fn assert_*(actual, expected)`.
  Do not put test-case-specific inputs or expected results in helpers as
  hardcoded constants. Keep case data in the test module, either inline in
  each test or in a table of cases (such as an array or vector) passed to the
  helper.
  For example, case data can remain beside the assertions:

  ```rust
  #[rstest::rstest]
  #[case("one", 1)]
  #[case("two", 2)]
  fn parses_count(#[case] input: &str, #[case] expected: usize) {
    assert_eq!(parse_count(input), expected);
  }
  ```

## Available scripts

- `scripts/measure-case` measures one exact unit-test case using
  `cargo-llvm-cov`, `cargo-nextest`, Rust LLVM tools, `rust-analyzer`, Python 3,
  and `jq`. Install the Rust analyzer component with
  `rustup component add rust-analyzer` if needed. Supply the worktree, package,
  library or binary target, case, source module, and any Cargo feature options.
  Run `scripts/measure-case --help` for the full interface.
  Paths to bundled scripts are relative to this skill directory; resolve them
  there independently of the selected worktree.
- On success the script writes a JSON object to stdout with the selected
  worktree, package, binary, case, report directory, and footprint summary.
  Progress and diagnostics go to stderr. The report directory contains
  `list.json`, `run.log`, `summary.json`, `coverage.txt`, `coverage.json`,
  `coverage.lcov`, `coverage-unfiltered.lcov`, and `covered-files.tsv`.
  Failed runs remove incomplete reports. Successful reports remain for
  comparison; remove only those report directories after use.

## Verify each unit test's execution footprint

For each new or modified test, including each parameterized case, identify the
implementation unit and contract its assertions verify. Invoke the bundled
script with the explicit target worktree. For example, with `WORKTREE` set to
its absolute path:

```bash
case_name=codegen_options::tests::defaults_preserve_existing_contract
scripts/measure-case --worktree "$WORKTREE" sql-fun-core --lib "$case_name" \
  --module sql-fun-core/src/codegen_options.rs
```

For a binary target use `--bin <name>` in place of `--lib`. Supply required
feature options after the case: `--features <features>`, `--all-features`, or
`--no-default-features`. The script fails if listing does not identify exactly
one runnable case, or if the run does not report exactly one pass for that case
and binary. Investigate missing, ignored, ambiguous, or unsupported cases and
report unresolved selection. Do not combine cases in one measurement.

To investigate a particular Rust dependency, add `--dependency <package>`.
This instruments that dependency and reruns the same case in a separate build
and profile directory. It keeps dependency measurements separate from the
workspace ratios and may incur a new build. The report directory also contains
`dependency.lcov` and the dependency run logs.

Specify `--module` as the exact worktree-relative path of the Rust source file
owning the implementation. The file scope includes its inline modules; separate
module files count outside it. Inspect the returned `summary` first. It reports
covered production lines inside and outside the file and their shares of the
total. It also reports the file's covered and executable lines and coverage
rate. Outside files are ranked by covered lines, with the top ten shown.
Excluded test and helper lines are counted separately.

Counts are unique LCOV source lines with a nonzero execution count; ratios use
covered production lines as the denominator. The coverage rate instead divides
the module's covered production lines by its executable production lines.
Embedded test-only syntax and `src/test_helpers.rs` or `src/test_helpers/` code
are excluded; production code reached through helpers remains in the footprint.
Lines mixing test and production syntax are reported as unclassified. A partial
summary or a null ratio is not a successful quality assessment. Empty production
footprints and target files containing no executable production lines have
explicit status values. A target absent from the report causes an error.
A measured status describes data availability, not test quality.

The `external_execution` summary separately counts covered source lines and
source files from the report with default filename exclusions disabled. Rust
sources outside the worktree are grouped by Cargo metadata when their source
paths identify a package; unknown ownership stays separate. These are source
attributions, not proof that an independently compiled crate ran. Macro
expansions can attribute caller code to a dependency's source. Non-Rust sources
are counted separately and never enter the workspace ratios.

The summary also reports observed external records discarded by the workspace
summarizer and observed records absent from the default filtered export. A null
count means no source records were available; zero means none of the available
records had a covered line. Neither proves that uninstrumented code did not run.
The script clears build profiles before the selected case, but test discovery
and process startup may still contribute execution. It does not request native
instrumentation. `--dependency` measures only the selected Rust dependency in
a second run; it does not measure native libraries or all dependencies.

Use the raw reports to investigate the summary and verify the contract. Counts
are execution evidence, not proof of assertions or a measure of necessity.
LLVM reports only instrumented, linked code in the selected configuration.
Its default test-file exclusions can omit test execution from the excluded
counts. Dependencies, macro expansions, subprocesses, and other feature paths
may be missing or attributed imperfectly. Test-only syntax hidden inside
macros or external test modules may not be identified. Record unresolved
limitations.

Compare the executed code with the intended contract. If unrelated units execute
excessively, trace the cause, such as a full parser or catalog initialized by a
fixture. Reduce the context or investigate production testability within the
authorized scope. Remeasure after changes and report remaining breadth or other
limitations, together with the case, unit, selected binary, and report evidence.
Do not use a numerical threshold as a substitute for this review. Run
`check-test-flow` separately; a passing regression run does not replace this
measurement.

The script reuses its dedicated `target/implement-unit-test-coverage` build
directory across invocations. Optional dependency builds use the separate
`target/implement-unit-test-dependency-coverage` directory. The script clears
only these directories' coverage profiles before each run and prevents
concurrent measurements from sharing them. A stale `measure.lock` prevents a
run; remove it only after confirming no measurement is running. The script does
not clean shared build directories. Reinvoke it for each case and remeasurement,
and retain separate reports for comparison.

For example, the existing
`ast::postgres::test_type_name_conversion::preserves_modifiers_and_array_dimensions`
case verifies common AST type-name conversion. It obtains the frontend type node
by parsing a complete SELECT expression:

```rust
use crate::{
    ast::{TryFromWithTokens, TypeName},
    syn::Opt,
    test_helpers::postgres_expression,
};
use ::sql_fun_core::IVec;

#[test]
fn preserves_modifiers_and_array_dimensions() {
    let node = postgres_expression("NULL::numeric(8, 2)[3][]")
        .as_type_cast()
        .get_type_name()
        .as_inner()
        .unwrap();
    let name = TypeName::try_from_with_tokens(&node, &IVec::default()).unwrap();
    assert_eq!(name.name.0, ["pg_catalog", "numeric"]);
    assert_eq!(name.array_bounds, [Some(3), None]);
    assert_eq!(name.modifiers.len(), 2);
    assert!(!name.set_of);
    assert!(!name.percent_type);
}
```

A temporary rewrite constructed the same relevant frontend fields directly and
kept every assertion:

```rust
use crate::{
    ast::{TryFromWithTokens, TypeName},
    syn::{Integer, IntegerBuilder, Node, NodeInner, TypeName as SynTypeName, TypeNameBuilder},
    test_helpers::SynBuilder,
};
use ::sql_fun_core::IVec;

#[test]
fn preserves_modifiers_and_array_dimensions() {
    let builder = SynBuilder::new();
    let integer = |value| {
        let integer = Integer::from(IntegerBuilder::default().ival(value).build().unwrap());
        Node::from(NodeInner::from(integer))
    };
    let modifier = |value| Node::from(NodeInner::from(builder.const_int4(value)));
    let node = SynTypeName::from(
        TypeNameBuilder::default()
            .names(builder.string_node_list(&["pg_catalog", "numeric"]))
            .type_oid(0)
            .setof(false)
            .pct_type(false)
            .typmods(builder.as_node_list(&[modifier(8), modifier(2)]))
            .typemod(-1)
            .array_bounds(builder.as_node_list(&[integer(3), integer(-1)]))
            .location(13)
            .build()
            .unwrap(),
    );
    let name = TypeName::try_from_with_tokens(&node, &IVec::default()).unwrap();
    assert_eq!(name.name.0, ["pg_catalog", "numeric"]);
    assert_eq!(name.array_bounds, [Some(3), None]);
    assert_eq!(name.modifiers.len(), 2);
    assert!(!name.set_of);
    assert!(!name.percent_type);
}
```

Both versions passed with the same measured target module,
`sql-fun-sqlast/src/ast/postgres.rs`, default features, Rust 1.101.0, and
cargo-llvm-cov 0.9.4:

| Setup | Inside lines (share) | Outside lines (share) | Module coverage |
| --- | --- | --- | --- |
| Parsed expression | 63 (12.60%) | 437 (87.40%) | 63/1,679 (3.75%) |
| Constructed node | 63 (36.00%) | 112 (64.00%) | 63/1,679 (3.75%) |

The unfiltered standard report attributed four covered lines in one external
Rust source file to `ctor` in both runs. Those lines were absent from the
filtered workspace export and can include test-process startup or macro code.
With `--dependency pg_query`, a separate run instrumented that Rust crate:

| `pg_query` Rust source | Parsed expression | Constructed node |
| --- | --- | --- |
| Covered lines | 76 | 0 observed |
| Source files with covered lines | 4 | 0 observed |
| Source files in the report | 11 | 11 |

The native PostgreSQL parser was not instrumented; its execution is unavailable
in both measurements. The zero above concerns only the mapped Rust source, not
native code or every dependency. The ordinary unfiltered reports had no
non-Rust source records, so their non-Rust execution counts were null.

The rewrite avoids parsing and converting the enclosing SELECT and cast nodes.
The remaining outside execution includes generated frontend accessors required
by the conversion. The module also contains many other converters, so its total
coverage rate does not determine the quality of this one case. These counts are
example evidence, not acceptance thresholds. Keep parser behavior covered at
its appropriate integration layer; the focused test verifies conversion of the
supplied frontend node. The temporary rewrite was not retained.

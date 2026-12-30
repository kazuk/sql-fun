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
6. If any changes were made, run `check-test-flow` to verify them. Address
   failures and rerun until it passes, following the repository's scope and
   timeout rules. Report the tests and any remaining verification limitations.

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

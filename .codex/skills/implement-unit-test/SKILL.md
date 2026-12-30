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

1. Open `source` and identify its implementation units and owned contracts.
   Inspect existing unit assertions, including invariants and boundary cases.
   Coverage gaps are signals; incidental integration execution is not proof
   that a unit contract is verified.
2. Identify meaningful missing unit contracts. If none are missing, report the
   inspected contracts and evidence; a high aggregate coverage figure alone is
   not sufficient for a no-change conclusion.
3. For an authorized missing contract, choose the smallest sufficient context
   and use direct assertions when sufficient. Investigate production
   responsibility separation when a unit is hard to test independently. Do not
   introduce public APIs, mocks, or abstractions solely for testability; keep
   refactoring within the authorized task scope.
4. Implement focused tests following the Rust test design and placement rules.
   Respect the regression test execution budget and scope rules in `AGENTS.md`.
5. If any changes were made, run `check-test-flow` to verify them. If it fails,
   follow the repository's failure and scope rules before rerunning it.

## Execution rules

- Place unit tests immediately after the implementation block or function they
  verify. Split inherent impl blocks where needed; preserve trait impls as
  described in `docs/internal-rules/rust-coding-guideline.md#test-placement`.
- Inspect and reuse existing crate-root `test_helpers` for reusable setup; add
  helpers there only when needed. Keep case-specific inputs and expected values
  in the test module. Small one-off setup statements can remain in the test.
- Same-crate unit tests can use `crate::test_helpers`. Integration tests under
  `tests/` compile as separate crates and cannot use the library's `#[cfg(test)]`
  helpers. An interaction contract, not a call chain, defines an integration
  test.
- Use SQL regression fixtures and Scrut for their respective observable
  integration contracts. Integration and unit tests can overlap when their
  assertions verify distinct contracts.

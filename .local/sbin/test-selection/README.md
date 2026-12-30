# Diff-scoped Rust unit-test selection

Run the selector from a clean checkout of the head commit:

```bash
.local/bin/select-unit-tests BASE HEAD [--features FEATURES] [--all-features] [--no-default-features]
```

`BASE` and `HEAD` name commits compared directly; the checkout must match `HEAD`.
The selector writes JSON to stdout and diagnostics to stderr. It uses Cargo's
normal feature defaults unless feature options are supplied. The output records
resolved commits, feature options, Rust and nextest versions, the analyzer commit,
changed units and parameter cases, candidate selections, and unresolved impacts.
The `unit` on a selection identifies the worktree-relative implementation file
and line range; `package`, target kind/name, binary ID and exact case name
identify a case for downstream measurement. A null `unit` means a changed test
was found but its implementation could not be established. Edges based on
adjacency are structural candidates; they do not establish assertion ownership.

The selector needs Git, Cargo, nextest and a working Rust toolchain. On first
use it clones rust-code-analysis, using the same shallow checkout approach as
the Rust complexity audit, and builds its helper under `target/test-selection`.
The checkout and build are reused. Remove that task-owned directory to refresh
the analyzer; its commit is included in the result. Cargo and nextest may also
build test binaries when listing a candidate target. This tool does not execute
selected test cases, measure coverage, replace standard verification, or add a
recurring check. It does not alter the complexity audit.

Only directly identifiable library and binary cases are selected. Unsupported
or ambiguous syntax, changes to shared items or configuration, missing cases,
ignored cases, unavailable inventories and uncertain boundaries are reported in
`unresolved`. Cases in external test modules can be selected, but their
implementation ownership requires review. Custom module paths may be unresolved.
Rust macros, configuration combinations, indirect dependencies and semantic
ownership are not fully analyzed; the listed cases are not a completeness
claim. Review placement findings and unknown impacts before interpreting an
empty selection. Rust's normal Cargo configuration and environment can affect
the inventory; use the same settings for later measurement.

To run the helper's focused functionality tests after the first invocation:

```bash
cargo test --manifest-path target/test-selection/selector/Cargo.toml
```

These on-demand tests are not part of `check-test-flow` or CI.

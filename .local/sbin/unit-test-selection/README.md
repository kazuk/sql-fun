# Select unit tests for a Git comparison

Run `.local/bin/select-unit-tests BASE HEAD` in a clean worktree at `HEAD`.
The arguments identify the two commits to compare directly. To select Cargo
features, use `--features FEATURES`, `--all-features`, or
`--no-default-features`.
The command writes versioned JSON to standard output and diagnostics to standard
error. Use `--help` for all options.

The selector requires Git, Python 3, Cargo, nextest, ast-grep, and `tar`.
It builds candidate test binaries in a temporary copy of the head commit; the
first run can take significant time. It does not execute the selected tests.
By default the snapshot and its build artifacts are removed when the command
ends. To reuse inventory builds, pass `--inventory-dir target/unit-test-selection`.
The selector recreates its committed source snapshot under that directory on
each run and retains its separate Cargo target directory. Cargo decides whether
artifacts can be reused for the selected features and configuration. Inventory
binaries are not coverage-instrumented binaries.

The result records changed old and new functions, exact runnable test cases,
source ranges, Cargo targets, tool versions, configuration, placement findings,
and unresolved selection problems. `status: unresolved` means the result needs
review; an empty selection does not establish that a change has no affected
tests.
Each case identifies its implementation file and assessment unit when known.
A changed test with unknown implementation has a null unit. The same case can
appear in several relationships and should be measured only once for the same
revision and configuration.

An affected `impl` is assessed as a whole. The selector includes all executable
cases in its immediately following test module, including for a trait impl.
The changed method ranges remain available as evidence; adjacency does not
establish what each assertion verifies. To narrow a trait impl's scope, a
trait method can delegate substantive logic to a private inherent method in
its own `impl`, followed by its focused test module:

```rust,ignore
impl HogeTrait for SomeType {
    fn some_what(&self) {
        self.some_what_trait_impl();
    }
}

impl SomeType {
    fn some_what_trait_impl(&self) {
        // Method logic
    }
}

#[cfg(test)]
mod test_some_what_trait_impl {
    // Focused tests for the inherent method
}
```

This is optional and does not replace tests of the trait contract.

A changed test function selects its exact nextest name and cases nested under
that name. Editing one case attribute can therefore select all instances of the
function. Ignored cases are not selected.

The selector treats code as test-only when its `cfg` condition is false with
`test` disabled and other predicates unknown. Ambiguous test-dependent
`cfg_attr` conditions are reported as unresolved.

Changes outside identifiable implementation and test units, including imports,
shared declarations, and configuration, are outside this selector's scope. It
does not infer downstream semantic impact. Some conditional modules and generated
tests cannot be mapped; selection and inventory failures are reported as
unresolved. Inventory is specific to the recorded configuration and cannot
establish behavior under other configurations. Selection is not a substitute
for `check-test-flow`.

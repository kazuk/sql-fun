# Rust coding guidelines for `sql-fun`

## Principle: Minimal Work, Maximal Maintainability

This coding guideline exists
**to minimize developer effort while keeping code clean**. It is not a
collection of idealistic rules that inflate implementation cost. Prefer the
solution that yields **the fewest moving parts** and
**least opportunity for dirt** over time.

### What this implies

- **Public surface = smallest necessary.**  
  Expose only types and functions; no need to access fields/variants and
  internal shapes.
- **Prefer simple patterns over ceremony.**  
  If a rule increases boilerplate without clear safety or clarity gains, don’t
  apply it.
- **Pay once, benefit always.**  
  Choose designs that reduce future edits (single source of truth, stable
  signatures).
- **Opt for standard derivations and conventions.**  
  Use `#[derive(...)]`, `From/TryFrom`, and newtype patterns to avoid ad-hoc
  glue code.
- **Localize decisions.**  
  Keep logic with the type/enum it belongs to (methods/impls over external
  `match`es).
- **Stable callers, flexible innards.**  
  Maintain constructor/ctor-like function signatures; feel free to change
  internals.
- **No premature abstraction.**  
  Don’t add traits/layers unless they demonstrably reduce call-site complexity
  or churn.

### Review rubric

- Does this change **reduce** future edit points (fewer files/places to touch)?
- Does it **shorten** call-site code or make it more self-documenting?
- Does any extra boilerplate deliver tangible safety/clarity? If not, remove it.
- Could the same effect be achieved with a **private field + ctor + method**
  instead of exposing structure?
- Will this remain easy to refactor without breaking public signatures?

> Aim for the **lowest hand-count** implementation that keeps the codebase hard
> to dirty and easy to change.

## Unimplemented functionality

- `todo!()` is Rust's standard-library macro for explicitly marking
  unimplemented functionality. It is the minimal, correct expression of that
  state, not a design defect to clean up.
- **Do not replace `todo!()` merely to express "not implemented" in another
  way.** Adding a dedicated error type, wrapper, abstraction, or fallback solely
  for that purpose is wasted work: it adds code to maintain without implementing
  any functionality.
- Preserve existing `todo!()` calls and their behavior during refactoring unless
  implementing the missing functionality or changing that behavior is explicitly
  within the task's scope. Replacing the marker is not progress toward
  implementing the feature.

## module structure

Place all file module declarations together after the module documentation
and inner attributes. Follow them with re-exports, imports and definitions.
Keep each attribute and doc comment with the item it describes.

Use private submodules and explicitly re-export the items other modules need.
Do not declare `pub(crate) mod` or widen module visibility to avoid this rule.
For costly test helpers, use `pub(super) mod heavy;` under the crate's
`test_helpers` module. Re-export the required items inside `heavy` so callers
can see the cost.

```rust
mod input;
mod output;

pub use self::output::Report;

use self::input::{Reader, Source};
use crate::{config::Options, names::Name};
use ::url::Url;
use std::io::Error as IoError;
```

### Module file paths

- Do not use the legacy `mod.rs` module layout. Use self-named module files
  such as `foo.rs` instead of `foo/mod.rs`. This applies to production code,
  tests, and test helper modules.
- The workspace `clippy::mod_module_files` lint enforces this rule for source
  modules, but exempts integration-test paths. Check test module layouts during
  review as well.
- Follow Rust's default module file resolution conventions. Place module files
  where a plain `mod name;` declaration resolves them without an explicit path.
- Do not add `#[path = "name.rs"]` when Rust already resolves that file by
  default. This applies to test modules as well as production modules.
- Use `#[path]` only when a deliberately non-standard module location is
  required; do not use it merely to restate the default path.

### Module boundaries

A module MUST establish a meaningful responsibility or encapsulation boundary.
Grouping related code is not, by itself, sufficient justification for creating
a module. The justification must explain the value of the boundary itself,
such as hiding implementation details, limiting the exposed operations, or
maintaining invariants across implementation elements. A function having a
clear responsibility does not by itself establish the need for a module.

- Do not create modules merely to split files, reduce line counts, group
  similar operations, collect tests, or accommodate code that is difficult to
  place.
- A module may encapsulate a cohesive operation together with its
  implementation and tests, provided the module boundary has a clear purpose.
- Even a small module is justified when it hides implementation details or
  provides a meaningful interface to its responsibility.
- Modules containing 100 lines or fewer SHOULD be reviewed for unnecessary
  boundaries. Line count is a review trigger, not a criterion for mandatory
  consolidation.
- When consolidating a module into its parent, move its items directly into
  the parent and eliminate the original module boundary. Replacing a file
  module with an inline module is not consolidation.

Before creating a module, identify its purpose. Its name and module-level
documentation SHOULD communicate that purpose. A description that only lists
the contained types or methods is insufficient. Use the stated purpose when
deciding whether a new item belongs in the module or whether the module
should be consolidated.

Focused local test modules immediately following the implementation under
test, and integration-test modules verifying contracts between components,
follow the separate test-placement rules.

During review, ask:

1. What responsibility does this module own?
2. What implementation details does it hide, and what interface does it expose?
3. What encapsulation or architectural clarity would be lost if the module
   boundary were removed?

An increase in source-file length alone is not sufficient justification for
retaining a module boundary.

### Visibility and module interfaces

Choose visibility based on the intended module interface and the complete
visibility path, not on the apparent restrictiveness of individual visibility
modifiers. In particular, `pub(super)` is not inherently better encapsulation
than `pub` inside a private module.

### Implementation ownership

- Place inherent implementations in the module defining the type or its
  descendant modules. Re-exporting a type does not transfer implementation
  ownership to the re-exporting module. When relocating code, verify the actual
  defining module, including inline modules, rather than relying only on file
  names or import paths.

### Test design and review

A unit test verifies a contract owned by the implementation under test. Choose
the smallest inputs and context sufficient for that contract, and assert directly
when that is enough. Avoid routing a focused assertion through a broad harness
or relying on incidental execution of the implementation. Review invariants and
boundary cases as well as ordinary behavior; add tests for meaningful missing
unit contracts within the authorized scope.

Review production code for testability as well as the tests themselves. When a
unit is difficult to exercise independently, investigate whether ordinary
separation of responsibilities would make its contract accessible. Do not add
public APIs, mocks, or abstractions solely to make a test possible. Keep any
refactoring within the task's authorized scope.

Coverage is an important measure for identifying missing focused unit tests.
Incidental execution by broad tests can conceal unit-test deficiencies, and
coverage alone does not establish assertion correctness. Integration execution
does not establish unit-test sufficiency. Review the assertions and flag both
poor tests and missing meaningful unit contracts,
even when all checks pass. Different layers may cover the same behavior when
they verify different contracts. Use SQL regression fixtures for SQL-observable
contracts and Scrut for CLI-observable contracts.

### Test placement

Inline modules are prohibited except for focused tests. Give each inline
test module its own `#[cfg(test)]` guard, even when an enclosing module
already has one. Keep additional feature or platform guards separate.

- **Test placement is mandatory (MUST), not a stylistic preference.**
  Unit tests MUST be placed immediately after the implementation block or
  function they verify, in a focused local test module. Do not collect unit
  tests at the end of a source file or move them into separate test files or
  distant `tests` modules merely for organization. Parameterized tests follow
  the same rule. Embedded tests under `src/` are unit tests. Genuine Rust
  integration tests belong in the crate-root `tests/` directory.
- Determine the implementation under test from the behavior asserted, rather
  than the function called directly by the test. Parsing helpers, dispatchers,
  and public analysis entry points may provide the test harness without owning
  the asserted behavior. Place the test immediately after the implementation
  responsible for that behavior. Split test groups that cover distinct
  responsibilities.
- Calling multiple functions or passing through multiple layers does not by
  itself make a test an integration test. Use integration-test placement when
  the asserted contract concerns the interaction between independent
  components. Explain that contract when its scope is not apparent.
- Mechanical adjacency and successful compilation do not establish
  test-placement compliance. Review the assertions and identify the
  implementation responsible for the behavior they verify.
- **Split inherent impl blocks where needed (MUST).** An inherent `impl Type`
  block MUST be split into multiple inherent impl blocks when necessary to place
  a focused unit-test module immediately after the method or implementation it
  verifies. Associated methods follow the same placement rule as standalone
  functions; keeping an inherent impl together does not justify distant tests.
  Trait implementations (`impl Trait for Type`) are exempt from splitting:
  preserve the coherent trait implementation and place its tests as close as
  possible after that implementation.
- When modifying an implementation, inspect the placement of its existing unit
  tests and correct placement violations in the affected implementation area.
  Unrelated legacy violations can be corrected incrementally.
- Test code SHOULD stay at roughly the same abstraction level as the behavior
  under test.  
  Identify repeated low-level setup in unit tests. Examples include writing
  fixture files,
  assembling TOML strings, or enumerating environment variables. Move that setup
  behind domain-oriented helpers in a `test_helpers` module.
- Repeated setup in tests MUST be expressed in terms of the test's intent, not
  the storage or transport details.  
  Prefer helpers such as `write_metadata_project(...)` or `TestMetadataEnvs`
  over open-coded `write_file`, raw `HashMap` assembly, or large inline fixture
  literals at each call site.
- When a test reads like filesystem choreography or key-value plumbing instead
  of a specification of behavior, treat that as a design smell in the test
  code.  
  Raise the abstraction in `test_helpers` until the test body primarily
  communicates the scenario, action, and assertion.
- **Test helper ownership is crate-wide (MUST).** All reusable test setup,
  fixture builders, and helper definitions MUST reside in the crate-root
  `test_helpers` module or its descendants, across every workspace crate.
  Feature-specific helpers are not an exception: place them in a suitably named
  `test_helpers` submodule rather than beside feature implementations.
  Do not create nested/local `test_helpers` modules under `ast`, `sem`,
  `cli`, `server`, or other feature modules.
- Before writing a new test helper, inspect the crate's existing
  `test_helpers` modules; reuse, extend, or consolidate existing helpers
  instead of duplicating setup logic. Keep test assertions and test-case
  scenarios adjacent to the implementation under test; move reusable setup
  out, not the tests themselves. Small one-off setup statements in a test
  body are not standalone helper definitions.

```rust
impl Foo {
    pub fn new(value: i32) -> Self {
        Self { value }
    }
}

#[cfg(test)]
mod test_foo_new {
    use crate::Foo;

    #[test]
    fn constructs_foo_with_value() {
        let foo = Foo::new(10);
        assert_eq!(10, foo.value);
    }
}

// Resume the inherent implementation after the focused constructor tests.
impl Foo {
    pub fn value(&self) -> i32 {
        self.value
    }
}
```

```rust
#[cfg(test)]
mod test_metadata_args {
    use crate::test_helpers::{TestMetadataEnvs, write_metadata_project_with_cte};

    #[test]
    fn applies_metadata_related_environment_values() {
        let fixture =
            write_metadata_project_with_cte(&project_dir, "fixture", "qa", "cte")
            .expect("metadata fixture");
        let envs = TestMetadataEnvs::new()
            .with_metadata_project_with_cte(&fixture, "qa")
            .with_sql_dialect("postgresql")
            .into_map();

        // test body now describes behavior instead of setup mechanics
    }
}
```

### String literals in tests

- Choose string literal syntax to make the behavior under test apparent.
  When testing structured text such as JSON or SQL, prefer raw string literals
  (`r#"..."#`) over ordinary strings cluttered with escaped quotes or
  backslashes. Preserve the text's readability at the call site.
- Use ordinary string literals with explicit escape sequences (`\n`, `\r`,
  `\t`, `\0`, etc.) when the control characters themselves affect the test
  conditions or expected result.
- When both structured content and control characters matter, keep the content
  in a raw string literal and express the relevant control characters
  separately, for example with `concat!`. This makes the framing condition
  distinguishable from the payload.
- This is a readability rule, not a requirement to externalize fixtures or
  rewrite harmless literals. In particular, retain exact bytes and malformed
  input when their representation is part of the test.

```rust
// Test the JSON payload as readable text.
let response = r#"{"jsonrpc":"2.0","id":0,"result":"OK"}"#;

// Test that the same payload ends with a newline.
let framed_response = concat!(
    r#"{"jsonrpc":"2.0","id":0,"result":"OK"}"#,
    "\n",
);
```

### Test helper cost

- Place helpers that perform costly initialization or processing in a
  `test_helpers::heavy` submodule. This also applies to helpers that incur that
  cost indirectly by calling other helpers. Classify the processing cost of
  using the helper in a fresh test process, not the fixture's data size. Examples
  include parsing the full builtin schema or starting an external service.
- Keep the cost visible at the call site. Do not re-export heavy helpers from
  `test_helpers` or hide them behind ordinary wrappers or aliases. Import the
  `heavy` module and call `heavy::helper(...)`, or retain `heavy` in the qualified
  path when using a helper or fixture type.
- Briefly document each heavy helper's costly work, the behavior that requires
  it, and whether initialization is repeated or its result is shared. When
  sharing results, specify the scope of sharing, such as within one process or
  across processes. Callers should not need to inspect the implementation to
  understand this cost contract.
- Account for [nextest's process-per-test execution model](https://nexte.st/docs/design/how-it-works/).
  Process-local caches such as `OnceLock` or `LazyLock` do not amortize
  initialization across independent test cases, including cases generated by
  `rstest`. A process-local cache alone is not a reason to classify a costly
  helper as lightweight.
- Choose the smallest execution scope sufficient for the contract, even when an
  existing helper provides a broader setup. Use lightweight, domain-oriented
  helpers when they can verify the intended behavior. Use heavy helpers when
  the real catalog, service, or other costly setup is part of what the test
  verifies, and briefly state why it is needed in the test. Documenting the
  cost of a heavy helper does not by itself justify using it. Do not inherit a
  heavy setup solely because a neighboring test uses it. Heavy helpers are not
  prohibited, and grouping independent cases into one test solely to share
  initialization is not a substitute for appropriate setup.
- This convention does not require strict execution-time thresholds, per-test
  cost measurements, or repeated investigations of fixture internals. Maintain
  the cost classification and contract with the helper rather than asking each
  caller to rediscover them.

### Compile-time test cost

- Treat `trybuild` as a high-cost compiler-test harness, not a routine way to
  assert that an API cannot be misused. Compiling test fixtures and their
  dependencies can dominate the cost of a small set of negative cases;
  snapshot maintenance adds further work. Do not introduce or copy a harness
  merely because another crate already uses one.
- Prefer [Rustdoc `compile_fail` examples](https://doc.rust-lang.org/rustdoc/write-documentation/documentation-tests.html#compile_fail)
  for public API boundaries such as ownership, visibility, and unavailable
  mutation methods when compilation rejection is the required guarantee.
  Include a positive compiling example and keep negative examples minimal so
  unrelated setup errors do not satisfy the test. Rustdoc still has compilation
  costs; it is not a promise of cost-free validation.
- Use [trybuild](https://docs.rs/trybuild/1.0.121/trybuild/) when its diagnostic
  snapshots or other harness-specific capabilities are part of the requirement,
  such as checking a procedural macro's error message and source location.
  Briefly state why those capabilities are needed; preserve meaningful coverage
  rather than replacing diagnostic assertions with generic compilation failure.
- Give compile-time tests a maintained local/CI execution path. Rustdoc examples
  require an explicit `cargo test --doc` invocation for the relevant crate and
  feature configurations; `cargo doc` and nextest alone do not execute them.
  When evaluating cost, distinguish Cargo preparation/dependency compilation
  from test execution. Do not require per-test timing measurements or assume
  that changing harnesses eliminates the underlying compilation work.

### Parameterized tests with `rstest`

- Prefer `#[rstest::rstest]` when independent input examples exercise the same
  behavior. Each example should be a separate test case so the test runner can
  report, filter, and rerun it individually. Avoid hiding independent examples
  inside a loop in one `#[test]` function.
- Use `#[case]` for related inputs and expected results. Give cases meaningful
  names, such as `#[case::empty(...)]`, when they help identify the scenario.
- Use `#[values(...)]` for independent dimensions whose combinations all need
  coverage. Multiple value parameters generate a Cartesian product; keep the
  dimensions focused and use explicit cases when only selected combinations
  are meaningful.
- Keep loops when iteration is part of one scenario, such as applying a
  sequence of state transitions or checking every item in one result. Keep
  assertions for that scenario together; separate unrelated behaviors into
  focused tests.
- Use the qualified macro path rather than importing `rstest`, following the
  macro import rule below. Parameterization does not change the test placement
  or domain-oriented setup requirements above.

Related inputs and expectations belong in named cases:

```rust
#[rstest::rstest]
#[case::zero("0", 0)]
#[case::positive("42", 42)]
fn parses_integer_text(#[case] input: &str, #[case] expected: u32) {
    assert_eq!(input.parse::<u32>().unwrap(), expected);
}
```

Independent dimensions can use values to cover every combination:

```rust
#[rstest::rstest]
fn parses_integer_with_surrounding_whitespace(
    #[values("", " ", "\t")] leading: &str,
    #[values("", " ", "\t")] trailing: &str,
) {
    let input = format!("{leading}42{trailing}");
    assert_eq!(input.trim().parse::<u32>().unwrap(), 42);
}
```

### Importing items

For imports and re-exports, use `self::` for child modules, including private
children, and `crate::` for other paths within the crate. Use `std::` for
the standard library and `::crate_name::` for external crates. Apply these
rules to each root of a grouped import, including aliases. A scoped group
supplies the prefix for all its branches. A local `macro_rules!` definition
can be re-exported by its bare name in the same scope.

The formatting step groups compatible declarations by crate. Keep distinct
visibility and conditional compilation boundaries intact.

Import items from the current crate at the module boundary. Use their local
names for types, trait bounds, generic arguments, impl targets, expressions,
patterns, constants and functions. This concentrates module dependencies in
`use` declarations, reducing edits when modules move. If names collide, use
`use ... as ...` rather than repeating the module path at each use site.

```rust
use crate::names::{FullName, TableName as LocalTableName};
use crate::factory::make;

fn build(name: FullName) -> LocalTableName {
    make(name)
}
```

The `import-local-path` ast-grep rule rejects `crate::`, `self::` and `super::`
paths outside imports, including paths in ordinary expressions. These examples
are rejected:

```rust
fn build(name: crate::names::FullName) {
    crate::factory::make(name);
    let limit = crate::constants::LIMIT;
}
```

The trait name in `impl Trait for Type` may remain qualified. Its generic
arguments and the target type still require imports:

```rust
use crate::names::{FullName, TableName};

impl crate::traits::Convert<FullName> for TableName {}
// Rejected: both the argument and the target repeat module dependencies.
impl crate::traits::Convert<crate::names::FullName>
    for crate::names::TableName {}
```

Use `crate::` for parent-module imports, including in tests; `use super::...`
is rejected by `no-parent-import`. A child module dedicated to implementing
inherent methods on its parent's type may use `impl super::Hoge { ... }`.
This exception covers only the direct parent type, not arbitrary parent paths
or a trait impl's target. Keep the module's purpose clear during review;
ast-grep cannot resolve the type's definition or verify that purpose.

The lint operates on Rust syntax, without name resolution or macro expansion.
It checks explicitly rooted local paths; imported module paths such as
`names::FullName`, external-crate paths and standard-library paths retain their
existing conventions. Macro names, attributes and macro token trees are excluded:
macros keep qualified names under the rule below, and generated references must
preserve caller hygiene. Strings, comments, documentation examples and visibility
restrictions such as `pub(in super::super)` are not importable references.
Generated and vendored source files are excluded from the maintained-source scan.

- `*` import is prohibited. (including `prelude` import)
- macro importing is prohibited. (including derive / proc-macro)  
  Do NOT!

    ```rust
    use ::serde::Deserialize;

    #[derive(Deserialize)]
    pub struct SomeWhat(String)
    ```

  Good

    ```rust
    #[derive(serde::Deserialize)]
    pub struct SomeWhat(String);
    ```

- importing just `Error` MUST be rename.

    ```rust
    use std::io::Error as StdIoError;
    ```

  prefer

    ```rust
    fn file_io_function() -> Result<SomeWhat, std::io::Error>
    ```

- importing `Result` is prohibited.
  Do NOT!

    ```rust
    use ::anyhow::Result;
    ```

## for `lib.rs`

- Require lint configurations
  - `#![deny(missing_docs)]`
- In principle, `pub mod` is prohibited.  
  Symbols should be re-exported from the crate’s top level,  
  except in cases where it is clearly beneficial for users to see separate
  modules. One example is defining distinct concepts such as `syn` / `sem` that
  would
  otherwise conflict.

## Struct definitions

- Struct fields must omit all visibility modifiers, including named fields and
  tuple fields in newtypes and other tuple structs.
  All access must go through constructors, getters, or methods to maintain
  encapsulation and allow future changes without breaking the public API.
  This prohibition includes restricted field visibility such as `pub(crate)`,
  `pub(super)`, `pub(self)`, and `pub(in ...)`. Do not widen field visibility
  to make code relocation or cross-module access compile. Use the owner's
  existing operations, or add the smallest necessary constructor, read accessor,
  or domain operation. Do not replace direct field access with unrestricted
  mutable access that exposes the same representation.
- Constructors
  - For single-parameter cases, it is recommended to implement `From` or
    `TryFrom` instead of providing a constructor.
  - SHOULD take parameters by reference.  
    If ownership is required, perform `copy`/`clone` inside the constructor and
    store it in `self`.

    DO NOT!

    ```rust
    fn new( value: String ) -> Self { Self(value) }
    ```

    Good

    ```rust
    fn new( value: &str ) -> Self { Self(value.to_string()) }
    ```

- Getter method
  - DO NOT prefix `get_`.
  - SHOULD return a reference to the item, except for `Copy` types.
  - Always consider **whether a getter is truly necessary**.  
    If the struct already provides higher-level operations that combine reading
    and updating, exposing a separate getter may be unnecessary.
- Setter method
  - Prefix with `set_`
  - SHOULD take parameters by reference. If ownership is required, perform
    `copy`/`clone` inside the setter and store it in `self`.
  - Always consider **whether a setter is truly necessary**.  
    If the struct already provides domain-specific operations that cover the
    update, exposing a generic setter should be avoided.

## Enum definitions

- **Provide per-variant constructors**, and use them to create values outside
  the type's implementation instead of constructing variants directly. Keep
  constructor signatures focused on semantic inputs, rather than requiring
  callers to construct internal payload types.
  - The purpose is to keep callers independent of the internal representation,
    not merely to standardize construction syntax. For example, changing
    `enum SomeWhat` into `struct SomeWhat(SomeWhatPayload)` should not require
    rewriting callers if its constructors and methods retain the same interface.
- Having a `match` on an `enum` outside of the `enum` itself is a
  **code smell**.  
  Whenever possible, logic depending on enum variants should be encapsulated
  within methods or trait implementations defined for the enum. This also
  applies to variant destructuring with `if let`, `let ... else`, and
  `matches!`: constructors alone do not isolate callers if they still depend on
  variants when reading values. Prefer methods that express the caller's intent.
- Variant definition
  - `struct` variant is prohibited. replace with tuple struct variant.  
    Do NOT!

    ```rust
    enum SomeWhat {
        NameAndVersion { name: String, version: String }
    }
    ```

    prefer

    ```rust
    struct NameAndVersion{ name: String, version: String }
    enum SomeWhat {
        NameAndVersion(NameAndVersion)
    }
    ```

    - Rationale: struct variants tend to make
      **consumer-side `match` blocks messy**.  
      They expose field names and layout at every call site, encourage ad-hoc
      deconstruction across the codebase, and turn minor field changes into
      widespread, breaking edits. Using a newtype variant keeps the enum concise
      and centralizes payload behavior on a dedicated struct. It simplifies
      dispatch inside the enum's implementation; it is not a reason to expose
      variant matching to callers. Use constructors and methods at the call
      site.

      Messy with a struct variant:

        ```rust
        enum SomeWhat {
            NameAndVersion { name: String, version: String },
        }

        match v {
            SomeWhat::NameAndVersion { name, version } => {
                // every site repeats field names / layout
            }
        }
        ```

      Keep construction and variant dispatch inside the type:

        ```rust
        struct NameAndVersion { name: String, version: String }

        impl NameAndVersion {
            pub fn name(&self) -> &str { &self.name }
            pub fn version(&self) -> &str { &self.version }
        }

        enum SomeWhat {
            NameAndVersion(NameAndVersion),
        }

        impl SomeWhat {
            pub fn name_and_version(name: &str, version: &str) -> Self {
                Self::NameAndVersion(NameAndVersion {
                    name: name.to_owned(),
                    version: version.to_owned(),
                })
            }

            pub fn name(&self) -> &str {
                match self {
                    Self::NameAndVersion(value) => value.name(),
                }
            }

            pub fn version(&self) -> &str {
                match self {
                    Self::NameAndVersion(value) => value.version(),
                }
            }
        }

        // Callers depend on the interface, not the variants or payload layout.
        let value = SomeWhat::name_and_version("example", "1.0");
        let _ = (value.name(), value.version());
        ```

- Error enums
  - SHOULD take parameters by reference.  
    If ownership is required, perform `copy`/`clone` inside the constructor and
    store it in `self`.
  - **Provide per-variant constructors**.
    - Prefer helpers that return `Result<T, Self>` for guard-style usage.
    - Prefer `#[track_caller]` to preserve call sites in diagnostics.
    - If the condition indicates a bug, **panic in `#[cfg(test)]`** to surface
      it early.

    prefer

    ```rust
    impl SomeError {
        #[track_caller]
        pub fn required_somewhat_not_found<T>(message: &str)
          -> Result<T, Self> 
        {
            #[cfg(test)]
            panic!("bug found! {}", message);

            #[cfg(not(test))]
            Err(Self::RequiredSomewhatNotFound(message.to_string()))
        }
    }

    ```

## Syntax and AST conversion

Keep syntax-to-semantic conversion code declarative at its entry points. A
reader should be able to see which source shape becomes which semantic shape
without tracing parsing details through the dispatch site.

- Use `From` for infallible one-to-one conversions and `TryFrom` for fallible
  one-to-one conversions. Put the conversion implementation on the semantic
  type being constructed.
- Moving an implementation across module boundaries is not sufficient if the
  operation remains owned by an adapter or wrapper instead of the type
  responsible for its result. Review both dependency direction and
  implementation ownership.
- Preserve the diagnostic guarantees supported by each parser. PostgreSQL
  conversions use `TryFromWithTokens` when `pg_query` supplies an AST location
  anchor: combine that anchor with the scanned token stream to retain reliable
  source locations in unresolved-AST diagnostics. `turso_parser`'s SQLite AST
  does not carry equivalent node locations, so SQLite conversions MUST NOT
  guess node-level spans from tokens alone. The dialect asymmetry is
  intentional: SQLite diagnostics have lower source-location fidelity rather
  than potentially incorrect locations.
- A `match` over a syntax enum MUST dispatch only. An arm may directly compose
  a payload conversion with the destination's variant constructor, such as
  `Self::null_test(NullTest::try_from(value)?)`, but MUST NOT construct the
  payload's fields or contain conversion-specific logic. Extract that work into
  an individual `From`/`TryFrom` implementation, or into a named type-local
  operation when the source types cannot distinguish the semantic result.
- When a conversion first constructs a semantic payload and then wraps it in
  an enum variant, perform those as separate steps. Convert the payload on its
  own type, then call the destination enum's per-variant constructor. The
  enum constructor owns boxing and variant representation details.
- Do not construct another semantic AST type's fields directly from an
  `Expr`/query conversion merely because that type is a variant payload. Move
  the syntax conversion to the payload type instead. For example, convert a
  syntax null test into `NullTest`, then construct `Expr::null_test(...)`.
- Use collection and optional conversion helpers only for their mechanical
  cases. `FromList`/`TryFromList` may collect element-wise `From`/`TryFrom`
  conversions; `FromOpt`/`TryFromOpt` may delegate optional values to the
  corresponding single-value conversion. Keep source-specific collection
  structure, ordering rules, context, or error enrichment in a type-local
  function rather than extending a generic helper.
- Do not hide a conversion rule in a `map` closure at the call site. Prefer a
  conversion trait, a `*Opt`/`*List` helper, or a named local conversion
  function. A closure is acceptable only when it performs local control flow
  rather than translating one domain type into another.

For example, keep the enum dispatch shallow and make the payload and variant
boundaries explicit:

```rust
impl TryFrom<&syn::Expression> for Expr {
    type Error = AnalysisError;

    fn try_from(value: &syn::Expression) -> Result<Self, Self::Error> {
        match value {
            syn::Expression::NullTest(value) => {
                Ok(Self::null_test(NullTest::try_from(value)?))
            }
            syn::Expression::Cast(value) => Ok(Self::cast(Cast::try_from(value)?)),
        }
    }
}

impl TryFrom<&syn::NullTest> for NullTest {
    type Error = AnalysisError;

    fn try_from(value: &syn::NullTest) -> Result<Self, Self::Error> {
        // construct NullTest here
    }
}

```

## Tuple

- MUST use tuple struct in public API, anonymous tuple can be use in short and
  limited scope. Do NOT!

  ```rust
  pub fn some_what_pair() -> (String, u32)
  ```

  prefer

  ```rust
  pub struct SomeWhatPair(String, u32);
  pub fn some_what_pair() -> SomeWhatPair;
  ```

## Function implementation

- Use explicit `if`/`else` instead of `bool::then` or `bool::then_some` for
  readability. These methods are disallowed by the repository's Clippy
  configuration.
- Prefer using `let ... else` for early exits.
- Prefer `if let` for single-pattern conditional execution.
- Treat **calling `.iter()` on a foreign type at the call site** as a code smell
  (inside the project).
  - Expose `.iter()` only for *external* consumers of the crate; *internal* code
    should prefer methods on the owning type that encapsulate iteration.
  - Provide a collection newtype and move traversal/transform logic onto it to
    avoid leaking `.iter()` from call sites.

    Do NOT:

    ```rust
    fn do_something(paths: Vec<Path>) {
        // BAD: accessing `iter` on a foreign type here
        if paths.iter().all(|p| p.exists()) {
            // perform something
        }
    }
    ```

    prefer

    ```rust
    pub struct PathCollection(Vec<Path>);

    impl PathCollection {
        pub fn exist_all(&self) -> bool {
            self.0.iter().all( |p| p.exist() ) // access iter on self
        }
    }

    fn do_something( paths: PathCollection ) {
        if paths.exist_all() { // call-site does not touch `.iter()`
            // perform something
        }
    }
    ```

### Guard external-only expensive APIs

Some public APIs perform expensive operations required by external consumers,
for example, enumerating a catalog for a server's listing API. Do not call
these APIs from internal processing merely because they are available.

- Document the operation's cost and its external-only contract in rustdoc.
- Guard the public entry point with a test-only panic to detect internal calls
  during the defining crate's unit tests:

  ```rust
  #[cfg(test)]
  panic!("This is an external-facing API. Internal use is prohibited.");
  ```

  Use `#[cfg(not(test))]` for the normal implementation where needed to avoid
  unreachable-code warnings.
- Keep normal internal operations separate and expose intent-specific methods
  rather than making callers enumerate and filter entire collections.
- Verify legitimate external use in the consuming crate's existing tests.
  Cargo compiles the dependency without `cfg(test)` for those tests. The guard
  detects calls exercised by the defining crate's unit tests; it does not
  statically prohibit calls or cover every execution path.

Apply this pattern only to APIs intentionally reserved for external use, not to
all public functions or all expensive operations.

### Grow shared operations

The collection traversal rule keeps syntax-specific interpretation small and
concentrates reusable decisions and operations in their responsible shared
types. Removing `.iter()` from a caller is a means to that design, not the
completion criterion.

- Check existing shared operations before implementing a decision or
  transformation in a syntax handler. If an operation is missing, extend the
  type responsible for that data or decision with an intent-revealing method.
  A first consumer is sufficient when the operation belongs to that shared
  responsibility; multiple callers are not a prerequisite.
- Keep syntax-specific decoding, placement rules, and syntax distinctions in
  the interpretation layer. Pass semantic inputs to shared operations instead
  of making shared types depend on a particular syntax node or handler.
- Do not avoid syntax-specific dependencies in shared code by reimplementing
  shared decisions or collection logic in each syntax handler. Such duplication
  is a more serious design failure than the dependency problem it attempts to
  avoid. Find the semantic operation and its responsible owner rather than
  choosing either form of misplaced logic.
- Encapsulate the complete logical operation. Index loops, repeated element
  lookups, and sequences of empty checks, replacement, and insertion can leak
  collection logic just as iterators do. Callers should request the intended
  result rather than reconstruct the operation from primitives.
- Moving a loop into a handler-specific helper or collection wrapper is not
  sufficient by itself. Prefer extending an applicable shared operation over
  adding another strategy. Keep total code size and the number of concepts
  small; introduce a new type only when it establishes a useful responsibility
  that existing types cannot express clearly.

During design and review, check both the handler and the shared implementation:

- Does the handler primarily interpret its syntax and compose shared operations?
- Does each shared operation belong to its owner's responsibility and accept
  semantic inputs without depending on a particular syntax representation?
- Are existing shared decisions reused, with missing capabilities added to their
  responsible owners rather than duplicated across handlers?
- Does the change reduce future implementation sites without merely relocating
  handler-specific code or adding unnecessary wrappers and code volume?

### Express intent above low-level mechanisms

- Write processing and coordination logic in terms of the operations it
  intends to perform. Readers should not need to reconstruct those intentions
  from sequences of low-level primitive operations.
- When channels, synchronization primitives, task handles, or similar
  mechanisms implement a domain protocol, encapsulate that protocol in an
  owning type. Prefer private fields and methods named after the intended
  operations over exposing primitive handles or their operations.
- Encapsulate the complete operation, including acquisition, ownership
  transfer, release, closure, and completion handling where applicable.
  A wrapper is insufficient if callers must still know and perform the
  underlying protocol in the correct order.
- Keep lifetime and failure guarantees with the owning type. Briefly document
  guarantees that affect callers, such as backpressure, cancellation, draining,
  and completion.
- Renaming a general-purpose operation to express domain-specific intent is
  a valid and encouraged abstraction, even when the method only forwards a
  single call. Its value is the meaning it communicates to readers.
- Do not require additional logic to justify an intent-revealing method.
  Evaluate wrappers by the clarity they provide to callers, not by their
  implementation size or complexity. Whether the compiler inlines or eliminates
  a method does not determine its readability value.
- Direct primitive use is appropriate inside these implementations and for
  simple local operations whose purpose is immediately apparent.

Review the callers as well as the wrapper:

- Can a reader understand what the processing does without knowing the
  underlying primitive's API?
- Does the caller express the desired operation, or manually assemble the
  steps required to achieve it?
- Can the primitive or protocol change without rewriting the processing logic?

### Keep method chains readable

- Use method chains for value navigation and transformation, not to obscure
  control flow or error handling.
- Introduce named intermediate values when a chain requires readers to
  mentally reconstruct types or execution paths. Choose names that make each
  value's role apparent.
- Prefer explicit guards and named operations when a chain combines
  validation, resource acquisition, side effects, or error handling in a way
  that hides the processing steps.
- Evaluate readability rather than imposing a fixed limit on chain length.
  A short chain can hide intent, while a longer sequence of straightforward
  transformations can remain clear.

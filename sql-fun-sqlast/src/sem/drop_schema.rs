//! Resolve direct schema drops and plan their registered catalog effects.

use std::collections::HashSet;

use crate::{
    ast,
    context::{
        ParseContext,
        dependency::{
            DependencyKind, DependencyRegistration, DependencyRemovalPlan, DependencyRemovalSource,
        },
    },
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior, SemAst,
        SourcePathWithSpan,
    },
};

/// Resolution of one DROP SCHEMA name in statement order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaTarget {
    /// An existing schema.
    Resolved(String),
    /// An absent schema skipped by IF EXISTS.
    Skipped(String),
    /// A required schema was absent.
    Missing(String),
}

impl SchemaTarget {
    fn resolved(name: &str) -> Self {
        Self::Resolved(name.to_owned())
    }

    fn skipped(name: &str) -> Self {
        Self::Skipped(name.to_owned())
    }

    fn missing(name: &str) -> Self {
        Self::Missing(name.to_owned())
    }
}

/// A PostgreSQL DROP SCHEMA statement with its validated catalog effects.
#[derive(Clone, Debug)]
pub struct DropSchema {
    targets: Vec<SchemaTarget>,
    if_exists: bool,
    behavior: DropDependencyBehavior,
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
}

impl DropSchema {
    /// Schema names in statement order, including repeated names.
    pub fn targets(&self) -> &[SchemaTarget] {
        &self.targets
    }

    /// Whether an absent target is skipped.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// The requested dependency behavior, including the PostgreSQL default.
    pub const fn behavior(&self) -> DropDependencyBehavior {
        self.behavior
    }

    /// Whether all targets and registered removals passed analysis.
    pub const fn is_applicable(&self) -> bool {
        self.removals.is_some()
    }

    /// Location of the initiating statement.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropSchema,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_schema(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_schema(statement),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropSchema,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            targets: Vec::new(),
            if_exists: ast.if_exists(),
            behavior: DropDependencyBehavior::from_ast(&ast.behavior()),
            source: context.get_source_path_with_span().cloned(),
            removals: None,
        };
        let Some(roots) = statement.resolve_roots(ast.names(), context)? else {
            return Ok(statement);
        };
        statement.removals = DependencyRemovalPlan::analyze_roots(
            context,
            roots,
            statement.behavior.is_cascade(),
            DependencyRemovalSource::from_schema_drop(&statement),
            AnalysisProblem::drop_schema_dependency,
            AnalysisProblem::drop_schema_unsupported_removal,
        )?;
        Ok(statement)
    }

    fn resolve_roots(
        &mut self,
        names: &[String],
        context: &mut impl ParseContext,
    ) -> Result<Option<Vec<DependencyRegistration>>, AnalysisError> {
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        let mut applicable = true;
        for name in names {
            if context.schema_definition(name).is_some() {
                self.targets.push(SchemaTarget::resolved(name));
                if seen.insert(name) {
                    roots.push(DependencyRegistration::schema_removal(
                        name,
                        DependencyKind::Normal,
                    ));
                }
            } else if self.if_exists {
                self.targets.push(SchemaTarget::skipped(name));
            } else {
                self.targets.push(SchemaTarget::missing(name));
                applicable = false;
                context.report_analysis_problem(AnalysisProblem::drop_schema_missing(name))?;
            }
        }
        if applicable {
            Ok(Some(roots))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, ObjectKind, StatementNode},
        context::{ParseContext, SchemaInfoWrite, dependency::DependencyIdentity},
        names::FullName,
        sem::{DropSchema, OwnershipIdentity, SchemaTarget},
        test_helpers,
        test_helpers::{apply, postgres, schema_creation_child as child},
    };

    #[rstest::rstest]
    #[case::forward("a, b")]
    #[case::reverse("b, a")]
    fn shared_dependent_is_removed_once(#[case] names: &str) -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA a; CREATE SCHEMA b;
            CREATE TABLE a.t(i integer); CREATE TABLE b.t(j integer);
            CREATE VIEW public.v AS SELECT i,j FROM a.t,b.t;",
        )?
        .freeze();
        let view = FullName::with_schema("public", "v");
        assert!(parent.catalog().get_view_impl(&view).is_some());
        let rejected = apply(
            child(parent.clone()),
            &format!("DROP SCHEMA {names} RESTRICT"),
        )?;
        assert_eq!(rejected.problems()[0].code(), "drop_schema_dependency");
        for name in ["a", "b"] {
            assert!(rejected.as_catalog().schema_definition(name).is_some());
        }
        let removed = apply(
            child(parent.clone()),
            &format!("DROP SCHEMA IF EXISTS absent, {names}, a CASCADE"),
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.as_catalog().get_view_impl(&view).is_none());
        for name in ["a", "b"] {
            let table = FullName::with_schema(name, "t");
            let id = parent.catalog().get_table_impl(&table).unwrap().id();
            assert!(removed.as_catalog().schema_definition(name).is_none());
            assert!(removed.as_catalog().get_table_impl(&table).is_none());
            assert!(
                removed
                    .as_catalog()
                    .registered_dependents(&DependencyIdentity::Schema(name.into()))
                    .is_empty()
            );
            assert!(
                removed
                    .as_catalog()
                    .dependency_targets(&DependencyIdentity::Table(id))
                    .is_empty()
            );
        }
        let fresh = apply(removed, "CREATE SCHEMA a; CREATE TABLE a.t(k integer);")?;
        assert!(fresh.problems().is_empty());
        assert!(
            !fresh
                .as_catalog()
                .registered_dependents(&DependencyIdentity::Schema("a".into()))
                .is_empty()
        );
        assert!(parent.catalog().get_view_impl(&view).is_some());
        Ok(())
    }

    #[test]
    fn detached_schema_starts_a_new_membership_history() -> testresult::TestResult {
        let original = postgres(
            "CREATE EXTENSION bundle; CREATE SCHEMA app;
            ALTER EXTENSION bundle ADD SCHEMA app;",
        )?
        .freeze();
        let member =
            OwnershipIdentity::named(ObjectKind::SCHEMA, &FullName::from_local_name("app"));
        let rejected = apply(child(original.clone()), "DROP SCHEMA app CASCADE")?;
        assert_eq!(rejected.problems()[0].code(), "drop_schema_dependency");
        assert_eq!(
            rejected.as_catalog().extension_membership(&member),
            Some("bundle")
        );
        let fresh = apply(
            child(original.clone()),
            "ALTER EXTENSION bundle DROP SCHEMA app;
            CREATE TABLE app.t(i integer); DROP TABLE app.t;
            DROP SCHEMA app; CREATE SCHEMA app;",
        )?;
        assert!(fresh.problems().is_empty(), "{:?}", fresh.problems());
        assert!(
            fresh
                .as_catalog()
                .extension_membership_history(&member)
                .is_empty()
        );
        assert!(
            fresh
                .as_catalog()
                .dependency_targets(&DependencyIdentity::Schema("app".into()))
                .is_empty()
        );
        assert_eq!(
            original.catalog().extension_membership(&member),
            Some("bundle")
        );
        Ok(())
    }

    #[test]
    fn missing_target_rejects_even_when_problems_are_consumed() -> testresult::TestResult {
        let mut context = postgres("CREATE SCHEMA keep")?;
        let statement = test_helpers::public_analysis_statement(
            "DROP SCHEMA keep, absent CASCADE",
            Dialect::postgres(),
        );
        let StatementNode::DropSchema(ast) = statement.node() else {
            panic!("expected DROP SCHEMA")
        };
        context.begin_parameter_type_analysis();
        let drop = DropSchema::analyze(ast, &mut context)?;
        assert_eq!(
            drop.targets(),
            &[
                SchemaTarget::resolved("keep"),
                SchemaTarget::missing("absent")
            ]
        );
        assert!(!drop.is_applicable());
        assert_eq!(
            context.analysis_state_mut().take_problems()[0].code(),
            "drop_schema_missing"
        );
        context.finish_analysis(Ok(()))?;
        let context = context.apply_drop_schema(&drop)?;
        assert!(context.problems().is_empty());
        assert!(context.as_catalog().schema_definition("keep").is_some());
        let continued = apply(context, "DROP SCHEMA keep")?;
        assert!(continued.as_catalog().schema_definition("keep").is_none());
        Ok(())
    }
}

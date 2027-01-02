//! Standalone removal of a method-qualified PostgreSQL operator class.
use crate::{
    ast::{DropAccessMethodObject as Syntax, DropBehavior},
    context::{
        DependentOperatorClass, ParseContext,
        dependency::{DependencyRemovalPlan, DependencyRemovalSource},
    },
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior, SemAst,
        SourcePathWithSpan,
        operator_family::{report_family_problem, require_index_method},
    },
};

/// Resolved target and preflighted catalog effects of DROP OPERATOR CLASS.
#[derive(Clone, Debug)]
pub struct DropOperatorClass {
    target: Option<FullName>,
    method: String,
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
    skipped: bool,
}
impl DropOperatorClass {
    /// Exact class found during analysis, including a blocked target.
    pub const fn target(&self) -> Option<&FullName> {
        self.target.as_ref()
    }
    /// Access method qualifying the target.
    pub fn method(&self) -> &str {
        &self.method
    }
    /// Whether the statement can apply, including an IF EXISTS no-op.
    pub const fn is_applicable(&self) -> bool {
        self.skipped || self.removals.is_some()
    }
    pub(crate) const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }
    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }
    pub(crate) fn analyze(
        ast: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut drop = Self {
            target: None,
            method: ast.target().method().to_owned(),
            source: context.get_source_path_with_span().cloned(),
            removals: None,
            skipped: false,
        };
        let method = ast.target().method();
        if !require_index_method(method, context)? {
            return Ok(drop);
        }
        let name = FullName::from_ast_name(ast.target().name())?;
        drop.target = context
            .lookup_operator_class(&name, method)
            .resolved_name()
            .cloned();
        let Some(key) = drop.target() else {
            drop.skipped = ast.if_exists();
            if !drop.skipped {
                report_family_problem(
                    context,
                    format!("operator class {name} does not exist for access method {method:?}"),
                )?;
            }
            return Ok(drop);
        };
        drop.removals = Self::plan(key, method, ast.behavior(), drop.source(), context)?;
        Ok(drop)
    }

    fn plan(
        key: &FullName,
        method: &str,
        behavior: &DropBehavior,
        source: Option<&SourcePathWithSpan>,
        context: &mut impl ParseContext,
    ) -> Result<Option<DependencyRemovalPlan>, AnalysisError> {
        let root = DependentOperatorClass::drop_registration(key, method, context);
        let cascade = DropDependencyBehavior::from_ast(behavior).is_cascade();
        DependencyRemovalPlan::analyze_roots(
            context,
            vec![root],
            cascade,
            DependencyRemovalSource::from_class_drop(source),
            |name| {
                AnalysisProblem::invalid_operator_family_declaration(format!(
                    "a dependency involving {name} blocks the operator class drop"
                ))
            },
            |name| {
                AnalysisProblem::invalid_operator_family_declaration(format!(
                    "cannot drop the operator class because {name} cannot be removed"
                ))
            },
        )
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &Syntax,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_operator_class(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_operator_class(statement),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        StringSpan,
        ast::ObjectKind,
        context::{MutSourcePathWithSpan, ParseContext},
        names::FullName,
        sem::{OperatorFamilyKey, OwnershipIdentity, PgBuiltInType, SourcePathWithSpan},
        test_helpers::{
            Masters, apply, schema_creation_child as child,
            set_search_path as configure_search_path,
        },
    };

    #[test]
    fn cascade_preserves_other_family_members_and_allows_recreation() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::int4());
        builtin.setup_type(PgBuiltInType::bool());
        let mut context = child(builtin.freeze());
        configure_search_path(&mut context, &["public"]);
        let context = apply(context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE OPERATOR <# (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE OPERATOR <=# (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE OPERATOR FAMILY f USING btree;
             ALTER OPERATOR FAMILY f USING btree ADD OPERATOR 1 <# (integer, integer);
             CREATE OPERATOR CLASS c DEFAULT FOR TYPE integer USING btree FAMILY f AS OPERATOR 3 === (integer, integer);
             CREATE OPERATOR CLASS sibling FOR TYPE integer USING btree FAMILY f AS OPERATOR 2 <=# (integer, integer);
             CREATE OPERATOR CLASS c FOR TYPE integer USING gist AS STORAGE integer;
             CREATE TABLE t (id integer CONSTRAINT pk PRIMARY KEY);
             CREATE INDEX ix ON t (id c);
             CREATE INDEX keep_ix ON t (id sibling);")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let class = FullName::with_schema("public", "c");
        let index = FullName::with_schema("public", "ix");
        let family = OperatorFamilyKey::new(FullName::with_schema("public", "f"), "btree");
        let table = FullName::with_schema("public", "t");
        let pk = FullName::with_schema("public", "pk");
        let parent = context.freeze();
        let original = parent.catalog().operator_class_id(&class, "btree").unwrap();
        let blocked = apply(
            child(parent.clone()),
            "DROP OPERATOR CLASS public.c USING btree RESTRICT;",
        )?;
        assert_eq!(blocked.problems().len(), 1);
        assert!(
            blocked
                .as_catalog()
                .operator_class_definition(&class, "btree")
                .is_some()
        );
        assert!(blocked.as_catalog().get_index_impl(&index).is_some());
        assert!(blocked.as_catalog().get_index_impl(&pk).is_some());
        assert!(
            blocked
                .as_catalog()
                .get_table_impl(&table)
                .unwrap()
                .constraint("pk")
                .is_some()
        );
        assert_eq!(
            blocked
                .as_catalog()
                .operator_family(&family)
                .unwrap()
                .member_count(),
            3
        );
        let mut context = child(parent.clone());
        configure_search_path(&mut context, &["public"]);
        let source = SourcePathWithSpan::new("direct-drop.sql", &StringSpan::new(7, 53));
        context.set_source_path_with_span(&source);
        let removed = apply(context, "DROP OPERATOR CLASS c USING btree CASCADE;")?;
        removed.assert_operator_class_deleted(
            parent
                .catalog()
                .operator_class_definition(&class, "btree")
                .unwrap(),
            &source,
        );
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(
            removed
                .as_catalog()
                .operator_class_definition(&class, "btree")
                .is_none()
        );
        assert!(
            removed
                .as_catalog()
                .operator_class_by_id(original)
                .is_none()
        );
        assert!(
            removed
                .as_catalog()
                .operator_class_definition(&class, "gist")
                .is_some()
        );
        assert!(removed.as_catalog().get_index_impl(&index).is_none());
        assert!(removed.as_catalog().get_index_impl(&pk).is_none());
        assert!(
            removed
                .as_catalog()
                .get_table_impl(&table)
                .unwrap()
                .constraint("pk")
                .is_none()
        );
        assert!(
            removed
                .as_catalog()
                .get_index_impl(&FullName::with_schema("public", "keep_ix"))
                .is_some()
        );
        assert_eq!(
            removed
                .as_catalog()
                .operator_family(&family)
                .unwrap()
                .member_count(),
            2
        );
        let recreated = apply(removed,
            "CREATE OPERATOR CLASS c DEFAULT FOR TYPE integer USING btree FAMILY f AS OPERATOR 3 === (integer, integer);
             CREATE INDEX ix ON t (id c);")?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        assert!(recreated.as_catalog().get_index_impl(&index).is_some());
        let replacement = recreated
            .as_catalog()
            .operator_class_id(&class, "btree")
            .unwrap();
        assert_ne!(replacement, original);
        assert!(!recreated.has_operator_class_tombstone(&class, "btree"));
        assert!(
            recreated
                .as_catalog()
                .operator_class_by_id(original)
                .is_none()
        );
        assert!(parent.catalog().operator_class_by_id(original).is_some());
        Ok(())
    }

    #[test]
    fn master_class_outside_pg_catalog_survives_cascade() -> testresult::TestResult {
        let context = apply(
            child(Masters::new().context().freeze()),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             DROP OPERATOR CLASS IF EXISTS public.ops USING btree CASCADE;",
        )?;
        assert_eq!(context.problems().len(), 1);
        let name = FullName::with_schema("public", "ops");
        assert!(
            context
                .as_catalog()
                .operator_class_definition(&name, "btree")
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn extension_member_remains_owned_after_rejected_cascade() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = apply(
            child(builtin.freeze()),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;",
        )?;
        context.enter_extension_script("probe", Some("public"));
        let installed = apply(
            context,
            "CREATE OPERATOR CLASS public.c FOR TYPE integer USING btree AS STORAGE integer;",
        )?;
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let class = FullName::with_schema("public", "c");
        let member =
            OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_CLASS, &class, "btree");
        let rejected = apply(
            child(installed.freeze()),
            "DROP OPERATOR CLASS IF EXISTS public.c USING btree CASCADE;",
        )?;
        assert_eq!(rejected.problems().len(), 1);
        assert!(
            rejected
                .as_catalog()
                .operator_class_definition(&class, "btree")
                .is_some()
        );
        assert_eq!(
            rejected.as_catalog().extension_membership(&member),
            Some("probe")
        );
        Ok(())
    }
}

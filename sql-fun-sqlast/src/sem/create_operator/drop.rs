use crate::{
    AstAndContextPair, ast,
    ast::DropBehavior,
    context::{
        BaseParseContext, DependentOperator, ParseContext, SchemaFileContext,
        dependency::{
            DependencyIdentity, DependencyRegistration, DependencyRemovalPlan,
            DependencyRemovalSource,
        },
    },
    names::{FullName, OperatorName},
    sem::{
        AnalysisError, AnalysisProblem, OperatorFamilyId, OperatorId, OperatorIdentity,
        OwnershipIdentity, SemAst, SourcePathWithSpan, ViewId,
    },
};

/// The outcome for one written DROP OPERATOR target.
#[derive(Clone, Debug)]
pub enum DropOperatorTarget {
    /// An exact operator signature was found.
    Resolved(Box<OperatorIdentity>),
    /// IF EXISTS permitted a missing operator or operand type.
    Skipped,
    /// Resolution failed.
    Rejected,
}

/// An analyzed PostgreSQL DROP OPERATOR statement.
#[derive(Clone, Debug)]
pub struct DropOperator {
    source: Option<SourcePathWithSpan>,
    targets: Vec<DropOperatorTarget>,
    behavior: DropBehavior,
    valid: bool,
    removals: Option<DependencyRemovalPlan>,
}

/// Identity of a catalog removal registration.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CascadeTarget {
    /// A view in the relation namespace.
    View(ViewId),
    /// The members contributed by one overload to an operator family.
    OperatorFamily(OperatorFamilyId, OperatorId),
}

/// Catalog action registered for an object subject to cascading deletion.
pub trait CascadeRemoval: std::fmt::Debug + Send + Sync {
    /// Identity used to replace and deduplicate this registration.
    fn target(&self) -> CascadeTarget;

    /// Dependency diagnostic for RESTRICT, or absence for automatic removal.
    fn restrict_problem(
        &self,
        name: Option<&FullName>,
        context: &dyn BaseParseContext,
    ) -> Option<String>;

    /// Class identities removed by a family action.
    fn operator_class_dependencies(&self) -> &[DependencyIdentity] {
        &[]
    }

    /// Clone the registered action.
    fn clone_box(&self) -> Box<dyn CascadeRemoval>;

    /// Removals registered through this object's dependents.
    fn dependents(&self, _edges: &[DependencyRegistration]) -> Vec<Box<dyn CascadeRemoval>> {
        Vec::new()
    }

    /// Apply the removal to the effective catalog.
    ///
    /// # Errors
    /// Returns an error if the catalog cannot apply the registered removal.
    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError>;
}

impl Clone for Box<dyn CascadeRemoval> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

impl DropOperator {
    /// Resolution outcomes in statement order.
    pub fn targets(&self) -> &[DropOperatorTarget] {
        &self.targets
    }

    /// Whether the statement requested CASCADE.
    pub fn cascade(&self) -> bool {
        self.behavior == DropBehavior::Cascade
    }

    /// Whether PostgreSQL accepts the analyzed statement.
    pub const fn valid(&self) -> bool {
        self.valid
    }

    /// Whether the statement can update the catalog.
    pub const fn applicable(&self) -> bool {
        self.removals.is_some()
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropOperator,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_operator(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::DropOperator(Box::new(statement)),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropOperator,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            source: context.get_source_path_with_span().cloned(),
            targets: Vec::with_capacity(ast.targets().len()),
            behavior: ast.behavior(),
            valid: true,
            removals: None,
        };
        for signature in ast.targets() {
            let target = Self::resolve_target(signature, ast.if_exists(), context)?;
            statement.valid &= !matches!(target, DropOperatorTarget::Rejected);
            statement.targets.push(target);
        }
        if statement.valid {
            statement.plan_removals(context)?;
        }
        Ok(statement)
    }

    fn plan_removals(&mut self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        let mut roots = Vec::new();
        for target in &self.targets {
            if let DropOperatorTarget::Resolved(identity) = target {
                let id = match identity.id() {
                    Some(id) => Some(id),
                    None => context.operator_id(identity),
                }
                .ok_or_else(|| {
                    AnalysisError::unexpected_input_error(
                        "resolved operator has no catalog identity",
                    )
                })?;
                roots.push(DependentOperator::drop_registration(id));
            }
        }
        if roots.is_empty() {
            return Ok(());
        }
        self.removals = DependencyRemovalPlan::analyze_roots(
            context,
            roots,
            self.cascade(),
            DependencyRemovalSource::from_operator_drop(self.source.as_ref()),
            |name| {
                AnalysisProblem::invalid_operator_declaration(
                    format!("a dependency involving {name} blocks the operator drop"),
                    None,
                )
            },
            |name| {
                AnalysisProblem::invalid_operator_declaration(
                    format!("cannot drop the operator because {name} cannot be removed"),
                    None,
                )
            },
        )?;
        self.valid = self.removals.is_some();
        Ok(())
    }

    fn resolve_target(
        signature: &ast::OperatorSignature,
        if_exists: bool,
        context: &mut impl ParseContext,
    ) -> Result<DropOperatorTarget, AnalysisError> {
        let name = match OperatorName::from_ast_name(signature.name()) {
            Ok(name) => name,
            Err(problem) => {
                problem.report_problem_to(context)?;
                return Ok(DropOperatorTarget::Rejected);
            }
        };
        let [left, right] = signature
            .operands()
            .each_ref()
            .map(|arg| arg.type_name().as_ref());
        let left_type = left
            .map(|ty| OwnershipIdentity::argument_type_from_ast(ty, context))
            .transpose()?
            .flatten();
        let right_type = right
            .map(|ty| OwnershipIdentity::argument_type_from_ast(ty, context))
            .transpose()?
            .flatten();
        if let Some(right_type) = right_type
            && (left.is_none() || left_type.is_some())
            && let Some((identity, _)) =
                OperatorIdentity::resolve(&name, left_type.as_ref(), &right_type, context)
        {
            return Ok(DropOperatorTarget::Resolved(Box::new(identity)));
        }
        if if_exists {
            return Ok(DropOperatorTarget::Skipped);
        }
        Self::reject(
            context,
            format!(
                "operator {} with the specified operand types does not exist",
                name.to_name_string()
            ),
        )
    }

    fn reject(
        context: &mut impl ParseContext,
        message: String,
    ) -> Result<DropOperatorTarget, AnalysisError> {
        let span = context.get_span().map(Into::into);
        context.report_analysis_problem(AnalysisProblem::invalid_operator_declaration(
            message, span,
        ))?;
        Ok(DropOperatorTarget::Rejected)
    }

    pub(crate) fn direct_dependent_removals(
        context: &impl ParseContext,
        identity: &OperatorIdentity,
    ) -> Vec<Box<dyn CascadeRemoval>> {
        if let Some(definition) = context.get_operator_op(identity.name(), identity.kind())
            && let Some(dependents) = identity.dependents(definition)
        {
            dependents.entries().to_vec()
        } else {
            Vec::new()
        }
    }

    pub(crate) fn apply(&self, context: &mut SchemaFileContext) -> Result<(), AnalysisError> {
        if let Some(plan) = &self.removals {
            plan.apply(
                context,
                DependencyRemovalSource::from_operator_drop(self.source.as_ref()),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        sem::OperatorKind, test_helpers, test_helpers::set_search_path as configure_search_path,
    };
    use std::path::Path;

    use crate::{
        context::{MutSourcePathWithSpan, ParseContext},
        names::{FullName, OperatorName, SchemaName},
        sem::{SemAst, create_operator::builtin},
        test_helpers::{TestParseContext, apply_ownership_sql, schema_layer, source_span},
    };

    #[test]
    fn grouped_drop_removes_defaults_and_rules_without_their_owners() -> testresult::TestResult {
        use crate::test_helpers;

        let parent = test_helpers::postgres(
            "CREATE FUNCTION op(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT 1';
             CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=op);
             CREATE OPERATOR ## (LEFTARG=integer, RIGHTARG=integer, FUNCTION=op);
             CREATE VIEW v AS SELECT 1 AS x, 2 AS y;
             ALTER VIEW v ALTER COLUMN y SET DEFAULT 42;
             ALTER VIEW v ALTER COLUMN x SET DEFAULT 1 %% 2;
             CREATE TABLE t (x integer, CONSTRAINT c CHECK ((x %% 1) IS NOT NULL));
             CREATE RULE keep_rule AS ON INSERT TO t DO ALSO SELECT new.x;
             CREATE RULE cond AS ON INSERT TO t WHERE ((new.x %% 1) IS NULL) DO NOTHING;
             CREATE RULE act AS ON INSERT TO t DO ALSO SELECT (new.x %% 1) ## 2;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let table = FullName::with_schema("public", "t");
        let view = FullName::with_schema("public", "v");
        let rules =
            test_helpers::rule_identities(&test_helpers::ownership_test_layer(&parent), &table);
        assert_eq!(rules.len(), 3);
        let rejected = apply_ownership_sql(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP OPERATOR ## (integer, integer), %% (integer, integer) RESTRICT",
        )?;
        assert!(
            matches!(rejected.ast(), SemAst::DropOperator(drop) if !drop.valid() && !drop.applicable())
        );
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP OPERATOR ## (integer, integer), %% (integer, integer) CASCADE;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let retained = child.as_catalog().get_table_impl(&table).unwrap();
        assert_eq!(test_helpers::rule_identities(&child, &table).len(), 1);
        assert_eq!(retained.table_check_expressions().count(), 0);
        let original = parent.catalog().get_table_impl(&table).unwrap();
        assert_eq!(original.table_check_expressions().count(), 1);
        let retained_view = child.as_catalog().get_view_impl(&view).unwrap();
        assert!(!retained_view.is_materialized());
        assert!(matches!(retained_view.column_defaults(), [(column, _)] if column.as_str() == "y"));
        for rule in rules {
            let survives = rule.name().name().as_str() == "keep_rule";
            assert_eq!(
                test_helpers::rule_identities(&child, &table).contains(&rule),
                survives
            );
            assert_eq!(child.as_catalog().rule(&rule).is_some(), survives);
            assert!(parent.catalog().rule(&rule).is_some());
            assert!(rejected.context().as_catalog().rule(&rule).is_some());
        }
        for name in ["%%", "##"] {
            let name = OperatorName::from_parts(Some("public"), name);
            assert!(
                rejected
                    .context()
                    .as_catalog()
                    .get_operator_op(&name, OperatorKind::Binary)
                    .is_some()
            );
            assert!(
                child
                    .as_catalog()
                    .get_operator_op(&name, OperatorKind::Binary)
                    .is_none()
            );
        }
        let original_view = parent.catalog().get_view_impl(&view).unwrap();
        assert!(!original_view.is_materialized());
        assert_eq!(original_view.column_defaults().len(), 2);
        Ok(())
    }

    #[test]
    fn class_dependency_blocks_restrict_and_cascades_from_a_child_layer() -> testresult::TestResult
    {
        use crate::{
            sem::{OperatorFamilyKey, PgBuiltInType},
            test_helpers::Masters,
        };

        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::int4());
        builtin.setup_type(PgBuiltInType::bool());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        configure_search_path(&mut context, &["public"]);
        let parent = test_helpers::apply(
            context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE FUNCTION cmp(integer, integer) RETURNS boolean LANGUAGE sql AS 'SELECT true';
             CREATE OPERATOR %% (LEFTARG = integer, RIGHTARG = integer, FUNCTION = cmp);
             CREATE OPERATOR ## (LEFTARG = integer, RIGHTARG = integer, FUNCTION = cmp);
             CREATE OPERATOR FAMILY loose_drop_ops USING btree;
             ALTER OPERATOR FAMILY loose_drop_ops USING btree ADD OPERATOR 3 ## (integer, integer);
             CREATE OPERATOR CLASS drop_ops FOR TYPE integer USING btree AS OPERATOR 3 %% (integer, integer);
             CREATE TABLE indexed_values (id integer);
             CREATE INDEX ix ON indexed_values (id drop_ops);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let class = FullName::with_schema("public", "drop_ops");
        let family = OperatorFamilyKey::new(class.clone(), "btree");
        let index = FullName::with_schema("public", "ix");
        let table = FullName::with_schema("public", "indexed_values");
        let restricted = apply_ownership_sql(
            schema_layer(Path::new("restrict.sql"), &parent),
            "DROP OPERATOR %% (integer, integer) RESTRICT",
        )?;
        assert!(matches!(restricted.ast(), SemAst::DropOperator(drop) if !drop.valid()));
        assert!(
            restricted
                .context()
                .as_catalog()
                .get_index_impl(&index)
                .is_some()
        );
        let dropped = apply_ownership_sql(
            schema_layer(Path::new("cascade.sql"), &parent),
            "DROP OPERATOR %% (integer, integer) CASCADE",
        )?;
        assert!(matches!(dropped.ast(), SemAst::DropOperator(drop) if drop.applicable()));
        let child = dropped.into_context().freeze();
        assert!(child.catalog().get_index_impl(&index).is_none());
        assert!(child.catalog().get_table_impl(&table).is_some());
        assert!(parent.catalog().get_index_impl(&index).is_some());
        assert!(
            child
                .catalog()
                .operator_class_definition(&class, "btree")
                .is_none()
        );
        assert!(
            child
                .catalog()
                .operator_family(&family)
                .unwrap()
                .member_count()
                == 0
        );
        assert!(
            parent
                .catalog()
                .operator_class_definition(&class, "btree")
                .is_some()
        );
        assert_eq!(
            parent
                .catalog()
                .operator_family(&family)
                .unwrap()
                .member_count(),
            1
        );

        let loose =
            OperatorFamilyKey::new(FullName::with_schema("public", "loose_drop_ops"), "btree");
        let automatic = apply_ownership_sql(
            schema_layer(Path::new("automatic.sql"), &parent),
            "DROP OPERATOR ## (integer, integer) RESTRICT",
        )?;
        assert!(matches!(automatic.ast(), SemAst::DropOperator(drop) if drop.applicable()));
        assert!(
            automatic
                .context()
                .as_catalog()
                .operator_family(&loose)
                .unwrap()
                .member_count()
                == 0
        );
        assert_eq!(
            parent
                .catalog()
                .operator_family(&loose)
                .unwrap()
                .member_count(),
            1
        );
        Ok(())
    }

    #[test]
    fn rejects_group_with_missing_overload_then_removes_one_overload() -> testresult::TestResult {
        let mut inventory = TestParseContext::default();
        inventory.set_get_search_path_result(&[SchemaName::from("public")]);
        for name in ["int4", "bool"] {
            inventory.setup_type(builtin(name));
        }
        let base = inventory.freeze();
        let mut context = schema_layer(Path::new("operators.sql"), &base);
        context.set_source_path_with_span(&source_span());
        for sql in [
            "CREATE FUNCTION op(integer, integer) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE FUNCTION op(integer) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=op)",
            "CREATE OPERATOR %% (RIGHTARG=integer, FUNCTION=op)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let parent = context.freeze();
        let operator = OperatorName::from_parts(Some("public"), "%%");
        let restricted = apply_ownership_sql(
            schema_layer(Path::new("restrict.sql"), &parent),
            "DROP OPERATOR public.%% (NONE, integer), public.%% (boolean, boolean)",
        )?;
        assert!(matches!(restricted.ast(), SemAst::DropOperator(drop) if !drop.valid()));
        assert!(
            restricted
                .context()
                .as_catalog()
                .get_operator_op(&operator, OperatorKind::RightUnary)
                .is_some()
        );
        assert!(
            restricted
                .context()
                .as_catalog()
                .get_operator_op(&operator, OperatorKind::Binary)
                .is_some()
        );

        let cascaded = apply_ownership_sql(
            schema_layer(Path::new("cascade.sql"), &parent),
            "DROP OPERATOR public.%% (integer, integer) CASCADE",
        )?;
        assert!(matches!(cascaded.ast(), SemAst::DropOperator(drop) if drop.applicable()));
        let child = cascaded.into_context().freeze();
        assert!(
            child
                .catalog()
                .get_operator_op(&operator, OperatorKind::Binary)
                .is_none()
        );
        assert!(
            child
                .catalog()
                .get_operator_op(&operator, OperatorKind::RightUnary)
                .is_some()
        );
        assert!(
            parent
                .catalog()
                .get_operator_op(&operator, OperatorKind::Binary)
                .is_some()
        );
        Ok(())
    }
}

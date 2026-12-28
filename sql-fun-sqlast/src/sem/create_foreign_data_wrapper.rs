//! Validate wrapper declarations and apply their recorded catalog effects.

use std::collections::HashSet;

use ::sql_fun_core::analysis_problem::{
    FdwRoutineKind, ForeignDataWrapperFailure, ForeignDataWrapperProblem,
};

use crate::{
    AstAndContextPair,
    ast::{FdwOption, FdwRoutineClause, ForeignDataWrapper, ObjectKind},
    context::{ParseContext, RoutineId},
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, OwnershipIdentity, PgBuiltInType, SemAst, SemanticVisitor,
        TypeReference,
        search_path::{DatabaseNameError, postgres_local_name},
    },
};

/// Analyzed PostgreSQL foreign-data wrapper declaration.
#[derive(Clone, Debug)]
pub struct CreateForeignDataWrapper {
    syntax: ForeignDataWrapper,
    routines: FdwRoutineBindings,
    problems: Vec<ForeignDataWrapperProblem>,
    applicable: bool,
}

impl CreateForeignDataWrapper {
    /// Logical database-wide wrapper identifier.
    #[must_use]
    pub fn name(&self) -> &str {
        self.syntax.name()
    }

    /// Written handler identifier, including any qualification.
    #[must_use]
    pub fn handler(&self) -> Option<&[String]> {
        self.routines.handler()
    }

    /// Recorded outcomes for the routine clauses in source order.
    #[must_use]
    pub fn routines(&self) -> &[FdwRoutineBinding] {
        self.routines.as_slice()
    }

    pub(crate) fn validator_id(&self) -> Option<RoutineId> {
        self.routines.validator_id()
    }

    pub(crate) fn validator_identity(&self) -> Option<&OwnershipIdentity> {
        self.routines.validator_identity()
    }

    /// Declared option pairs in source order.
    #[must_use]
    pub fn options(&self) -> &[FdwOption] {
        self.syntax.options()
    }

    /// Whether the definition passed offline validation.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.applicable
    }

    /// Static validation failures recorded for this declaration.
    #[must_use]
    pub fn problems(&self) -> &[ForeignDataWrapperProblem] {
        &self.problems
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.routines.visit_references(visitor)
    }

    pub(crate) fn analyze(
        syntax: &ForeignDataWrapper,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            syntax: syntax.clone(),
            routines: FdwRoutineBindings::default(),
            problems: Vec::new(),
            applicable: true,
        };
        if context.foreign_data_wrapper(syntax.name()).is_some() {
            statement.reject(context, &ForeignDataWrapperFailure::DuplicateWrapper)?;
        }
        statement.resolve_routines(syntax, context)?;
        for name in FdwOption::duplicate_names(syntax.options()) {
            statement.reject(
                context,
                &ForeignDataWrapperFailure::DuplicateOption(name.to_owned()),
            )?;
        }
        Ok(statement)
    }

    fn reject(
        &mut self,
        context: &mut impl ParseContext,
        failure: &ForeignDataWrapperFailure,
    ) -> Result<(), AnalysisError> {
        self.applicable = false;
        let problem = ForeignDataWrapperProblem::new(self.name(), failure);
        context.report_analysis_problem(AnalysisProblem::foreign_data_wrapper(&problem))?;
        self.problems.push(problem);
        Ok(())
    }

    fn resolve_routines(
        &mut self,
        syntax: &ForeignDataWrapper,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let mut seen = HashSet::new();
        for clause in syntax.routines() {
            let (kind, parts) = match clause {
                FdwRoutineClause::Handler(parts) => (FdwRoutineKind::Handler, parts.as_deref()),
                FdwRoutineClause::Validator(parts) => (FdwRoutineKind::Validator, parts.as_deref()),
            };
            if !seen.insert(kind) {
                self.reject(context, &ForeignDataWrapperFailure::ConflictingClause(kind))?;
            }
            let (outcome, failure) = FdwRoutineOutcome::analyze(kind, parts, context);
            self.routines.push(FdwRoutineBinding { kind, outcome });
            if let Some(failure) = failure {
                self.reject(context, &failure)?;
            }
        }
        Ok(())
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &ForeignDataWrapper,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let definition = Self::analyze(syntax, &mut context)?;
        if definition.is_applicable() {
            context = context.register_foreign_data_wrapper(&definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateForeignDataWrapper(Box::new(definition)),
            context,
        ))
    }
}

#[cfg(test)]
mod test_catalog_application {
    use ::sql_fun_core::analysis_problem::ForeignDataWrapperFailure;
    use std::path::Path;

    use crate::{
        ast::ObjectKind,
        context::{ForeignDataWrapperInfoRead, OwnershipInfoRead, ParseContext},
        names::FullName,
        sem::{FdwRoutineOutcome, OwnerSpecification, OwnershipIdentity, SemAst},
        test_helpers::{apply_ownership_sql, ownership_context, schema_layer},
    };

    #[test]
    fn keeps_wrapper_options_and_ownership_across_layers() -> testresult::TestResult {
        let created = apply_ownership_sql(
            ownership_context(),
            r#"CREATE FOREIGN DATA WRAPPER "a.b" OPTIONS ("Mode" 'read', empty '')"#,
        )?;
        let base = created.into_context().freeze();
        let layer = schema_layer(Path::new("fdw-child.sql"), &base);
        let wrapper = layer.foreign_data_wrapper("a.b").unwrap();
        assert_eq!(wrapper.options()[0].name(), "Mode");
        assert_eq!(wrapper.options()[0].value(), "read");
        assert_eq!(wrapper.options()[1].value(), "");
        assert_eq!(
            layer.ownership_definitions(
                ObjectKind::FOREIGN_DATA_WRAPPER,
                &FullName::from_local_name("a.b")
            )[0]
            .owner(),
            Some(&OwnerSpecification::current_user()),
        );
        let result =
            apply_ownership_sql(layer, r#"ALTER FOREIGN DATA WRAPPER "a.b" OWNER TO alice"#)?;
        let expected =
            OwnershipIdentity::foreign_data_wrapper(base.foreign_data_wrapper_id("a.b").unwrap());
        assert_eq!(
            expected.display(result.context()).as_deref(),
            Some(r#"foreign data wrapper "a.b""#)
        );
        assert_eq!(
            result.ast().ownership_change().unwrap().applied_identity(),
            Some(&expected)
        );
        assert_eq!(
            result.context().ownership_definitions(
                ObjectKind::FOREIGN_DATA_WRAPPER,
                &FullName::from_local_name("a.b")
            )[0]
            .owner()
            .unwrap()
            .resolved_role()
            .unwrap()
            .name(),
            "alice",
        );
        let result = apply_ownership_sql(
            result.into_context(),
            r#"GRANT USAGE ON FOREIGN DATA WRAPPER "a.b" TO bob"#,
        )?;
        let granted = result.into_context().freeze();
        let result = apply_ownership_sql(
            schema_layer(Path::new("fdw-grandchild.sql"), &granted),
            r#"REVOKE USAGE ON FOREIGN DATA WRAPPER "a.b" FROM bob"#,
        )?;
        let definition = &result.context().ownership_definitions(
            ObjectKind::FOREIGN_DATA_WRAPPER,
            &FullName::from_local_name("a.b"),
        )[0];
        assert_eq!(definition.identity(), &expected);
        let inherited = &granted.ownership_definitions(
            ObjectKind::FOREIGN_DATA_WRAPPER,
            &FullName::from_local_name("a.b"),
        )[0];
        assert_eq!(definition.owner(), inherited.owner());
        assert_eq!(inherited.privilege_declarations().len(), 1);
        let declarations = definition.privilege_declarations();
        assert_eq!(declarations.len(), 2);
        assert_eq!(declarations[0].privileges()[0].name(), "usage");
        assert_ne!(declarations[0].operation(), declarations[1].operation());
        assert_eq!(
            base.ownership_definitions(
                ObjectKind::FOREIGN_DATA_WRAPPER,
                &FullName::from_local_name("a.b")
            )[0]
            .owner(),
            Some(&OwnerSpecification::current_user()),
        );
        Ok(())
    }

    #[test]
    fn retains_clause_outcomes_without_publishing_rejected_dependencies() -> testresult::TestResult
    {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE FUNCTION public.bad_handler() RETURNS text LANGUAGE sql AS 'SELECT NULL'",
        )?
        .into_context();
        let result = apply_ownership_sql(
            context,
            "CREATE FOREIGN DATA WRAPPER rejected NO HANDLER HANDLER public.bad_handler VALIDATOR missing",
        )?;
        let SemAst::CreateForeignDataWrapper(wrapper) = result.ast() else {
            panic!("expected a retained wrapper declaration");
        };
        assert!(!wrapper.is_applicable());
        let [explicit_none, opaque_handler, missing_validator] = wrapper.routines() else {
            panic!("expected an outcome for every clause");
        };
        assert!(matches!(
            explicit_none.outcome(),
            FdwRoutineOutcome::ExplicitNone
        ));
        assert!(opaque_handler.outcome().resolved_name().is_none());
        assert_eq!(
            wrapper.handler().expect("written handler"),
            ["public", "bad_handler"]
        );
        assert!(matches!(
            missing_validator.outcome(),
            FdwRoutineOutcome::NotFound(name) if name == &FullName::from_local_name("missing")
        ));
        assert_eq!(wrapper.problems().len(), 2);
        assert!(result.context().foreign_data_wrapper("rejected").is_none());
        assert!(
            result
                .context()
                .foreign_data_wrapper_id("rejected")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn rejected_wrapper_does_not_publish_even_without_delivered_diagnostics()
    -> testresult::TestResult {
        let mut context = ownership_context();
        context.begin_parameter_type_analysis();
        let result = apply_ownership_sql(
            context,
            "CREATE FOREIGN DATA WRAPPER retry OPTIONS (a 'first', a 'second')",
        )?;
        let SemAst::CreateForeignDataWrapper(wrapper) = result.ast() else {
            panic!("expected a retained wrapper declaration");
        };
        assert!(!wrapper.is_applicable());
        assert!(matches!(
            wrapper.problems()[0].failure(),
            ForeignDataWrapperFailure::DuplicateOption(option) if option == "a"
        ));
        let mut context = result.into_context();
        assert!(context.problems().is_empty());
        let suppressed = context.analysis_state_mut().take_problems();
        assert_eq!(suppressed.len(), 1);
        assert!(context.foreign_data_wrapper("retry").is_none());
        assert!(
            context
                .ownership_definitions(
                    ObjectKind::FOREIGN_DATA_WRAPPER,
                    &FullName::from_local_name("retry")
                )
                .is_empty()
        );
        let next = apply_ownership_sql(context, "CREATE FOREIGN DATA WRAPPER retry")?;
        assert!(next.context().foreign_data_wrapper("retry").is_some());
        Ok(())
    }
}

/// All clauses in declaration order, including rejected and explicit NO clauses.
#[derive(Clone, Debug, Default)]
struct FdwRoutineBindings {
    entries: Vec<FdwRoutineBinding>,
}

impl FdwRoutineBindings {
    fn push(&mut self, binding: FdwRoutineBinding) {
        self.entries.push(binding);
    }

    fn as_slice(&self) -> &[FdwRoutineBinding] {
        &self.entries
    }

    fn outcomes(&self) -> impl Iterator<Item = &FdwRoutineOutcome> {
        self.entries.iter().map(FdwRoutineBinding::outcome)
    }

    fn handler(&self) -> Option<&[String]> {
        self.outcomes().find_map(FdwRoutineOutcome::opaque_handler)
    }

    fn validator_id(&self) -> Option<RoutineId> {
        self.outcomes().find_map(FdwRoutineOutcome::validator_id)
    }

    fn validator_identity(&self) -> Option<&OwnershipIdentity> {
        self.outcomes()
            .find_map(FdwRoutineOutcome::validator_identity)
    }

    fn visit_references<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        for name in self.outcomes().filter_map(FdwRoutineOutcome::resolved_name) {
            visitor.schema_function(name)?;
        }
        Ok(())
    }
}

/// A routine clause and its recorded semantic outcome.
#[derive(Clone, Debug)]
pub struct FdwRoutineBinding {
    kind: FdwRoutineKind,
    outcome: FdwRoutineOutcome,
}

impl FdwRoutineBinding {
    /// The role of this clause's routine.
    #[must_use]
    pub const fn kind(&self) -> FdwRoutineKind {
        self.kind
    }

    /// The recorded outcome of this clause.
    #[must_use]
    pub const fn outcome(&self) -> &FdwRoutineOutcome {
        &self.outcome
    }
}

/// Recorded outcome for a handler or validator clause. An omitted clause has no binding.
#[derive(Clone, Debug)]
pub enum FdwRoutineOutcome {
    /// An explicit `NO HANDLER` or `NO VALIDATOR`.
    ExplicitNone,
    /// The identifier components could not be resolved in the selected database.
    InvalidName(Vec<String>),
    /// The routine qualifier names an unrecognized database.
    UnknownDatabase(Vec<String>),
    /// The routine qualifier names a related database whose schema is unavailable.
    RelatedDatabase(Vec<String>),
    /// No visible function matched the requested identifier and this clause's signature.
    NotFound(FullName),
    /// Written internal callback identifier, without routine lookup.
    OpaqueHandler(Vec<String>),
    /// Exact validator overload selected by lookup.
    Resolved(Box<OwnershipIdentity>, RoutineId),
}

impl FdwRoutineOutcome {
    fn opaque_handler(&self) -> Option<&[String]> {
        if let Self::OpaqueHandler(parts) = self {
            Some(parts)
        } else {
            None
        }
    }

    const fn validator_id(&self) -> Option<RoutineId> {
        if let Self::Resolved(_, id) = self {
            Some(*id)
        } else {
            None
        }
    }

    const fn validator_identity(&self) -> Option<&OwnershipIdentity> {
        if let Self::Resolved(identity, _) = self {
            Some(identity)
        } else {
            None
        }
    }

    /// Return the qualified binding when exact lookup succeeded.
    #[must_use]
    pub const fn resolved_name(&self) -> Option<&FullName> {
        match self.validator_identity() {
            Some(identity) => identity.legacy_name(),
            None => None,
        }
    }

    fn analyze(
        kind: FdwRoutineKind,
        parts: Option<&[String]>,
        context: &impl ParseContext,
    ) -> (Self, Option<ForeignDataWrapperFailure>) {
        let Some(parts) = parts else {
            return (Self::ExplicitNone, None);
        };
        if kind == FdwRoutineKind::Handler {
            return (Self::OpaqueHandler(parts.to_vec()), None);
        }
        let requested = match postgres_local_name(parts, context) {
            Ok(name) => name,
            Err(error) => {
                let (outcome, failure) = match error {
                    DatabaseNameError::InvalidName => (
                        Self::InvalidName(parts.to_vec()),
                        ForeignDataWrapperFailure::InvalidRoutineName(kind, parts.to_vec()),
                    ),
                    DatabaseNameError::Related(_) => (
                        Self::RelatedDatabase(parts.to_vec()),
                        ForeignDataWrapperFailure::CrossDatabaseRoutine(kind, parts.to_vec()),
                    ),
                    DatabaseNameError::Unknown(_) => (
                        Self::UnknownDatabase(parts.to_vec()),
                        ForeignDataWrapperFailure::UnknownRoutineDatabase(kind, parts.to_vec()),
                    ),
                };
                return (outcome, Some(failure));
            }
        };
        let arguments = [
            Some(PgBuiltInType::text().array_type()),
            Some(TypeReference::concrete_type_ref(
                &FullName::with_schema("pg_catalog", "oid"),
                false,
            )),
        ];
        let Some(function) = context.find_exact_function(&requested, &arguments) else {
            let failure = ForeignDataWrapperFailure::RoutineNotFound(kind, (&requested).into());
            return (Self::NotFound(requested), Some(failure));
        };
        let identity = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            function.name(),
            &function.overload().identity_arguments(),
        );
        let id = function.routine_id();
        (Self::Resolved(Box::new(identity), id), None)
    }
}

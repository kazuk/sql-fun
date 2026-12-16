use crate::{
    CacheContext,
    ast::Call,
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, FromClause, FuncCallArgs, FuncCallExpr,
        FunctionOverloadCollection, OverloadVariant, ScalarAnalysisContext, SemScalarExpr,
        WithClause,
        parameter_resolution::ParameterResolution,
        search_path::search_schemas,
        type_system::{ArgumentBindingCollection, SelectionFailure},
    },
};
use ::sql_fun_core::{
    IVec,
    analysis_problem::{ProcedureCallFailure, StringSpan},
};

/// PostgreSQL CALL with arguments retained in supplied order.
#[derive(Debug, Clone)]
pub struct ProcedureCall {
    name: FullName,
    arguments: IVec<FuncCallArgs>,
    binding: ProcedureBinding,
    variadic: bool,
}

/// Result of resolving a procedure invocation.
#[derive(Debug, Clone)]
pub enum ProcedureBinding {
    /// Qualified catalog declaration with original parameter modes.
    Resolved(FullName, Box<OverloadVariant>),
    /// No visible routine.
    Missing,
    /// The selected routine cannot be invoked by CALL.
    WrongKind,
    /// Invalid argument association or incompatible types.
    InvalidArguments,
    /// Several signatures ranked equally.
    Ambiguous,
    /// Selection depends on parameter types.
    Deferred(Vec<ProcedureCandidate>),
}

impl ProcedureBinding {
    fn resolved(target: &ProcedureCandidate) -> Self {
        Self::Resolved(target.name.clone(), Box::new(target.declaration.clone()))
    }
    const fn missing() -> Self {
        Self::Missing
    }
    const fn wrong_kind() -> Self {
        Self::WrongKind
    }
    const fn invalid_arguments() -> Self {
        Self::InvalidArguments
    }
    const fn ambiguous() -> Self {
        Self::Ambiguous
    }
    fn deferred(candidates: Candidates) -> Self {
        Self::Deferred(candidates.targets)
    }

    fn failure(&self, name: &FullName) -> Option<ProcedureCallFailure> {
        match self {
            Self::Missing => Some(ProcedureCallFailure::missing(name)),
            Self::WrongKind => Some(ProcedureCallFailure::wrong_kind(name)),
            Self::InvalidArguments => Some(ProcedureCallFailure::invalid_arguments(name)),
            Self::Ambiguous => Some(ProcedureCallFailure::ambiguous(name)),
            Self::Resolved(..) | Self::Deferred(_) => None,
        }
    }
}

/// A visible declaration retained while argument types are unresolved.
#[derive(Debug, Clone)]
pub struct ProcedureCandidate {
    name: FullName,
    declaration: OverloadVariant,
    procedure: bool,
}

impl ProcedureCandidate {
    /// Qualified routine name.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
    /// Original signature including output positions.
    pub const fn declaration(&self) -> &OverloadVariant {
        &self.declaration
    }
    /// Whether the declaration can be invoked by CALL if selected.
    pub const fn is_procedure(&self) -> bool {
        self.procedure
    }
}

#[derive(Default)]
struct Candidates {
    signatures: FunctionOverloadCollection,
    targets: Vec<ProcedureCandidate>,
}

impl Candidates {
    fn lookup(context: &impl ParseContext, name: &FullName) -> Self {
        let mut result = Self::default();
        if name.schema().is_some() {
            result.include(context, name);
        } else {
            for schema in search_schemas(context, false) {
                result.include(context, &name.replace_schema(&schema));
            }
        }
        result
    }

    fn infer(
        &self,
        context: &mut impl ParseContext,
        cache: &mut CacheContext,
        name: &FullName,
        arguments: &mut [SemScalarExpr],
        types: &ArgumentBindingCollection,
        valid: bool,
    ) -> Result<(), AnalysisError> {
        // Even a known result type can hide a parameter in a cast or subexpression.
        let signatures = if valid
            && arguments.iter().any(SemScalarExpr::requires_argument_type)
            && self.targets.iter().any(ProcedureCandidate::is_procedure)
        {
            self.signatures
                .routine_signatures(context, types, |index| self.targets[index].procedure)
        } else {
            Vec::new()
        };
        let constraints = ParameterResolution::infer_procedure(
            arguments,
            context,
            cache,
            &name.to_string(),
            &signatures,
        )?;
        context.set_parameter_constraints(&constraints);
        Ok(())
    }

    fn include(&mut self, context: &impl ParseContext, name: &FullName) {
        let earlier = self.signatures.len();
        for definition in context.routine_definitions(name) {
            for declaration in definition.overloads() {
                let signature = declaration.call_signature();
                if self.signatures.iter().take(earlier).any(|visible| {
                    context.same_catalog_signature(
                        &visible.identity_arguments(),
                        &signature.identity_arguments(),
                    )
                }) {
                    continue;
                }
                self.signatures.push(&signature);
                self.targets.push(ProcedureCandidate {
                    name: name.clone(),
                    declaration: declaration.clone(),
                    procedure: definition.is_procedure(),
                });
            }
        }
    }
}

impl ProcedureCall {
    /// Routine name as supplied.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
    /// Analyzed operands, including failed calls.
    pub fn arguments(&self) -> &[FuncCallArgs] {
        &self.arguments
    }
    /// Outcome of catalog lookup and overload selection.
    pub const fn binding(&self) -> &ProcedureBinding {
        &self.binding
    }
    /// Whether the caller explicitly supplied a variadic array.
    pub const fn variadic(&self) -> bool {
        self.variadic
    }

    pub(crate) fn analyze(
        ast: &Call,
        context: &mut impl ParseContext,
        cache: &mut CacheContext,
    ) -> Result<Self, AnalysisError> {
        let name = FullName::from_ast_name(ast.name())?;
        let mut arguments = SemScalarExpr::from_ast_scalar_list(
            ast.arguments(),
            context,
            &ScalarAnalysisContext::new(&WithClause::default(), &FromClause::default()),
        )?;
        let invalid = FuncCallExpr::validate_supplied_notation(
            context,
            &arguments,
            ast.argument_locations(),
        )?;
        let candidates = Candidates::lookup(context, &name);
        let types = ArgumentBindingCollection::from_expr_list(&arguments)
            .with_explicit_variadic(ast.variadic());
        let problem = candidates.signatures.binding_problem(&types);
        let valid = !invalid && problem.is_none();
        candidates.infer(context, cache, &name, &mut arguments, &types, valid)?;
        let mut call = Self {
            name,
            arguments: arguments
                .iter()
                .enumerate()
                .map(|(position, arg)| FuncCallArgs::new(arg, &None).at_position(position))
                .collect::<Vec<_>>()
                .into(),
            binding: ProcedureBinding::invalid_arguments(),
            variadic: ast.variadic(),
        };
        if !invalid && let Some(problem) = problem {
            context.report_analysis_problem(AnalysisProblem::call_argument(problem))?;
        }
        if valid {
            call.binding = call.resolve(context, candidates, arguments)?;
            if let Some(failure) = call.binding.failure(&call.name) {
                let span = ast
                    .location()
                    .map(|span| StringSpan::new(span.offset(), span.len()));
                context.report_analysis_problem(AnalysisProblem::procedure_call(failure, span))?;
            }
        }
        Ok(call)
    }

    fn resolve(
        &mut self,
        context: &mut impl ParseContext,
        candidates: Candidates,
        arguments: Vec<SemScalarExpr>,
    ) -> Result<ProcedureBinding, AnalysisError> {
        if candidates.signatures.is_empty() {
            return Ok(if context.get_function_by_name(&self.name).is_some() {
                ProcedureBinding::wrong_kind()
            } else {
                ProcedureBinding::missing()
            });
        }
        if arguments.iter().any(SemScalarExpr::requires_argument_type) {
            return Ok(
                if candidates
                    .targets
                    .iter()
                    .any(ProcedureCandidate::is_procedure)
                {
                    ProcedureBinding::deferred(candidates)
                } else {
                    ProcedureBinding::wrong_kind()
                },
            );
        }
        let types = ArgumentBindingCollection::from_expr_list(&arguments)
            .with_explicit_variadic(self.variadic);
        let selected = match candidates.signatures.select_call(context, &types) {
            Err(SelectionFailure::Ambiguous) => return Ok(ProcedureBinding::ambiguous()),
            Err(SelectionFailure::Missing) => return Ok(ProcedureBinding::invalid_arguments()),
            Ok(selected) => selected,
        };
        let target = &candidates.targets[selected.index()];
        if !target.procedure {
            return Ok(ProcedureBinding::wrong_kind());
        }
        let bound = FuncCallExpr::cast_common_call_operands(
            context,
            &target.name,
            &arguments.into(),
            selected.overload(),
            self.variadic,
            selected.common_inputs(),
        )?;
        self.arguments = target.declaration.restore_call_modes(&bound);
        Ok(ProcedureBinding::resolved(target))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        sem::{ProcedureBinding, SemAst},
        test_helpers::{common_types, schema_creation, statements::resolve_postgres},
    };

    #[test]
    fn retains_supplied_order_and_declaration_modes() -> ::testresult::TestResult {
        let mut context = schema_creation::postgres(
            "CREATE PROCEDURE public.p(IN x integer, OUT y integer) LANGUAGE sql AS 'SELECT x'",
        )?;
        let SemAst::Call(call) =
            resolve_postgres("CALL public.p(y => NULL, x => 1)", &mut context)?
        else {
            panic!("expected CALL")
        };
        let ProcedureBinding::Resolved(_, declaration) = call.binding() else {
            panic!("{call:?}")
        };
        assert!(declaration.params()[1].is_output());
        assert!(
            call.arguments()[0]
                .arg_definition()
                .as_ref()
                .unwrap()
                .is_output()
        );
        assert_eq!(Some("y"), call.arguments()[0].supplied_name());
        assert_eq!(1, call.arguments()[1].position());
        assert_eq!(
            Some("x"),
            call.arguments()[1]
                .arg_definition()
                .as_ref()
                .unwrap()
                .name()
                .map(String::as_str)
        );
        Ok(())
    }

    #[test]
    fn retains_failed_target_and_arguments() -> ::testresult::TestResult {
        let mut context = schema_creation::postgres("")?;
        let SemAst::Call(call) = resolve_postgres("CALL missing(1, y => NULL)", &mut context)?
        else {
            panic!("expected CALL")
        };
        assert!(matches!(call.binding(), ProcedureBinding::Missing));
        assert_eq!(Some("y"), call.arguments()[1].supplied_name());
        assert_eq!(1, call.arguments()[1].position());
        Ok(())
    }

    #[test]
    fn procedure_parameters_constrain_placeholders() -> ::testresult::TestResult {
        use crate::sem::{ParseContext, PgBuiltInType};
        use std::collections::BTreeMap;

        let mut context = schema_creation::postgres(
            "CREATE PROCEDURE public.p(x integer) LANGUAGE sql AS 'SELECT 1'",
        )?;
        let SemAst::Call(call) = resolve_postgres("CALL public.p($1)", &mut context)? else {
            panic!("expected CALL")
        };
        assert!(
            matches!(call.binding(), ProcedureBinding::Resolved(..)),
            "{call:?}"
        );
        let constraints = context.parameter_constraints();
        assert!(constraints.allows(&BTreeMap::from([(1, PgBuiltInType::int4())])));
        assert!(!constraints.allows(&BTreeMap::from([(1, PgBuiltInType::text())])));
        Ok(())
    }

    #[test]
    fn later_schema_can_supply_a_better_overload() -> ::testresult::TestResult {
        use crate::names::{FullName, SchemaName};
        use crate::sem::ParseContext;

        let mut context = schema_creation::postgres(
            "CREATE SCHEMA other; CREATE PROCEDURE other.p(x text) LANGUAGE sql AS 'SELECT 1'; \
             CREATE PROCEDURE public.p(x integer) LANGUAGE sql AS 'SELECT 1'",
        )?;
        context.set_search_path(&[SchemaName::from("other"), SchemaName::from("public")]);
        let SemAst::Call(call) = resolve_postgres("CALL p(1)", &mut context)? else {
            panic!("expected CALL")
        };
        let ProcedureBinding::Resolved(name, _) = call.binding() else {
            panic!("{call:?}")
        };
        assert_eq!(name, &FullName::with_schema("public", "p"));
        Ok(())
    }

    #[rstest::rstest]
    #[case::cast("CALL public.p($1::integer)")]
    #[case::nested("CALL public.p(($1::integer + 1)::integer)")]
    fn collects_typed_arguments(#[case] sql: &str) -> ::testresult::TestResult {
        use crate::sem::ParseContext;
        let mut context = schema_creation::postgres(
            "CREATE PROCEDURE public.p(x integer) LANGUAGE sql AS 'SELECT 1'",
        )?;
        let SemAst::Call(call) = resolve_postgres(sql, &mut context)? else {
            panic!("expected CALL")
        };
        assert!(
            matches!(call.binding(), ProcedureBinding::Resolved(..)),
            "{call:?}"
        );
        assert!(context.parameter_constraints().parameter(1).is_some());
        Ok(())
    }

    #[test]
    fn inferred_named_outputs_keep_modes() -> ::testresult::TestResult {
        use crate::sem::FunctionParam;
        let mut context = schema_creation::postgres(
            "CREATE PROCEDURE public.p(INOUT x integer, OUT y text) LANGUAGE sql AS 'SELECT x, x::text'",
        )?;
        let SemAst::Call(call) = resolve_postgres("CALL p(y => $2, x => $1)", &mut context)? else {
            panic!("expected CALL")
        };
        assert!(
            matches!(call.binding(), ProcedureBinding::Resolved(..)),
            "{call:?}"
        );
        assert!(matches!(
            call.arguments()[0].arg_definition(),
            Some(FunctionParam::Out(_))
        ));
        assert!(matches!(
            call.arguments()[1].arg_definition(),
            Some(FunctionParam::InOut(_))
        ));
        Ok(())
    }

    #[rstest::rstest]
    #[case::concrete("CALL f(1)", None, false)]
    #[case::hint("CALL f($1)", Some("int4"), false)]
    #[case::qualified("CALL public.f($1)", Some("int4"), true)]
    #[case::bigint("CALL f($1)", Some("int8"), true)]
    #[case::inferred("CALL f($1)", None, true)]
    fn competing_kinds(
        #[case] sql: &str,
        #[case] hint: Option<&str>,
        #[case] procedure: bool,
    ) -> ::testresult::TestResult {
        use crate::{
            context::ParameterTypeHintWrite,
            names::SchemaName,
            sem::{ParseContext, PgBuiltInType},
        };
        use std::collections::BTreeMap;
        let mut context = schema_creation::apply(
            schema_creation::child(common_types::context().freeze()),
            "CREATE SCHEMA other; CREATE FUNCTION other.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 1'; CREATE PROCEDURE public.f(integer) LANGUAGE sql AS 'SELECT 1'; CREATE PROCEDURE public.f(bigint) LANGUAGE sql AS 'SELECT 1'",
        )?;
        context.set_search_path(&[SchemaName::from("other"), SchemaName::from("public")]);
        if hint.is_some() {
            context.setup_typehinting(&[hint])?;
        }
        let SemAst::Call(call) = resolve_postgres(sql, &mut context)? else {
            panic!("expected CALL")
        };
        if sql.contains("$1") {
            assert!(context.parameter_constraints().parameter(1).is_some());
        }
        if sql == "CALL f($1)" && hint.is_none() {
            let constraints = context.parameter_constraints();
            assert!(!constraints.allows(&BTreeMap::from([(1, PgBuiltInType::int4())])));
            assert!(constraints.allows(&BTreeMap::from([(1, PgBuiltInType::int8())])));
        }
        if procedure {
            assert!(
                matches!(call.binding(), ProcedureBinding::Resolved(..)),
                "{call:?}"
            );
        } else {
            assert!(
                matches!(call.binding(), ProcedureBinding::WrongKind),
                "{call:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn unresolved_choice_preserves_qualified_candidates() -> ::testresult::TestResult {
        use crate::names::FullName;
        let mut context = schema_creation::postgres(
            "CREATE PROCEDURE public.p(integer) LANGUAGE sql AS 'SELECT 1'; \
             CREATE PROCEDURE public.p(text) LANGUAGE sql AS 'SELECT 1'",
        )?;
        let SemAst::Call(call) = resolve_postgres("CALL public.p($1)", &mut context)? else {
            panic!("expected CALL")
        };
        let ProcedureBinding::Deferred(candidates) = call.binding() else {
            panic!("{call:?}")
        };
        assert_eq!(candidates.len(), 2);
        assert!(candidates.iter().all(|candidate| candidate.is_procedure()
            && candidate.name() == &FullName::with_schema("public", "p")));
        assert_ne!(candidates[0].declaration(), candidates[1].declaration());
        assert!(call.arguments()[0].arg_definition().is_none());
        Ok(())
    }
}

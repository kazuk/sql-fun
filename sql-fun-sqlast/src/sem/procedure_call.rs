use crate::{
    CacheContext,
    ast::Call,
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, FromClause, FuncCallArgs, FuncCallExpr, FunctionModifiers,
        FunctionOverloadCollection, OverloadVariant, ScalarAnalysisContext, SemScalarExpr,
        WithClause,
        parameter_resolution::ParameterResolution,
        search_path::search_schemas,
        type_system::{ArgumentBindingCollection, SelectionFailure},
    },
};
use ::sql_fun_core::IVec;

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
    Deferred,
}

struct Candidate {
    name: FullName,
    declaration: OverloadVariant,
    procedure: bool,
}

#[derive(Default)]
struct Candidates {
    signatures: FunctionOverloadCollection,
    targets: Vec<Candidate>,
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

    fn procedure_signatures(&self) -> Vec<OverloadVariant> {
        self.signatures
            .iter()
            .zip(&self.targets)
            .filter(|(_, target)| target.procedure)
            .map(|(signature, _)| signature.clone())
            .collect()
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
                self.targets.push(Candidate {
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
        let arguments = SemScalarExpr::from_ast_scalar_list(
            ast.arguments(),
            context,
            &ScalarAnalysisContext::new(&WithClause::default(), &FromClause::default()),
        )?;
        let mut call = Self {
            name,
            arguments: arguments
                .iter()
                .enumerate()
                .map(|(position, arg)| FuncCallArgs::new(arg, &None).at_position(position))
                .collect::<Vec<_>>()
                .into(),
            binding: ProcedureBinding::InvalidArguments,
            variadic: ast.variadic(),
        };
        if FuncCallExpr::validate_supplied_notation(context, &arguments, ast.argument_locations())?
        {
            return Ok(call);
        }
        let candidates = Candidates::lookup(context, &call.name);
        let types = ArgumentBindingCollection::from_expr_list(&arguments)
            .with_explicit_variadic(call.variadic);
        if let Some(problem) = candidates.signatures.binding_problem(&types) {
            context.report_analysis_problem(AnalysisProblem::call_argument(problem))?;
            return Ok(call);
        }
        call.binding = call.resolve(context, cache, candidates, arguments, &types)?;
        let message = match call.binding {
            ProcedureBinding::Missing => format!("Procedure {} does not exist", call.name),
            ProcedureBinding::WrongKind => format!("{} is not a procedure", call.name),
            ProcedureBinding::InvalidArguments => format!(
                "No matching procedure for the supplied arguments to {}",
                call.name
            ),
            ProcedureBinding::Ambiguous => format!("Procedure call {} is ambiguous", call.name),
            _ => return Ok(call),
        };
        context.report_analysis_problem(AnalysisProblem::ProcedureCall(
            message,
            ast.location().map(|span| {
                ::sql_fun_core::analysis_problem::StringSpan::new(span.offset(), span.len())
            }),
        ))?;
        Ok(call)
    }

    fn resolve(
        &mut self,
        context: &mut impl ParseContext,
        cache: &mut CacheContext,
        candidates: Candidates,
        arguments: Vec<SemScalarExpr>,
        types: &ArgumentBindingCollection,
    ) -> Result<ProcedureBinding, AnalysisError> {
        if candidates.signatures.is_empty() {
            return Ok(if context.get_function_by_name(&self.name).is_some() {
                ProcedureBinding::WrongKind
            } else {
                ProcedureBinding::Missing
            });
        }
        if arguments.iter().any(SemScalarExpr::requires_argument_type) {
            let procedures = candidates.procedure_signatures();
            if procedures.is_empty() {
                return Ok(ProcedureBinding::WrongKind);
            }
            let mut invocation = FuncCallExpr::new(&self.name, &None, &self.arguments);
            let mut modifiers = FunctionModifiers::default();
            modifiers.set_flags(false, false, self.variadic, false);
            invocation.set_modifiers(modifiers);
            invocation.set_candidates(Some(procedures));
            let mut expression = SemScalarExpr::function_call(&invocation);
            let constraints =
                ParameterResolution::infer_expression(&mut expression, context, cache)?;
            context.set_parameter_constraints(&constraints);
            if let Some(result) = expression.function_call_snapshot() {
                self.arguments = result.args().clone();
            }
            return Ok(ProcedureBinding::Deferred);
        }
        let selected = match candidates.signatures.select_call(context, types) {
            Err(SelectionFailure::Ambiguous) => return Ok(ProcedureBinding::Ambiguous),
            Err(SelectionFailure::Missing) => return Ok(ProcedureBinding::InvalidArguments),
            Ok(selected) => selected,
        };
        let target = &candidates.targets[selected.index()];
        if !target.procedure {
            return Ok(ProcedureBinding::WrongKind);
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
        Ok(ProcedureBinding::Resolved(
            target.name.clone(),
            Box::new(target.declaration.clone()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        sem::{ProcedureBinding, SemAst},
        test_helpers::{schema_creation, statements::resolve_postgres},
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
        assert!(matches!(call.binding(), ProcedureBinding::Deferred));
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
}

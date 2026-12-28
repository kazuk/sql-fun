use crate::{
    ast::{AggregateOption, AggregateOptionValue, CreateAggregate, Literal, Name, ParameterMode},
    names::{FullName, OperatorName},
    sem::{
        AnalysisError, FunctionOverloadCollection, OperatorKind, OverloadVariant, ParallelSafety,
        ParseContext, SemanticVisitor, TypeReference,
        create_function::{CreateFunction, FunctionDeclarationOutcome},
        search_path::{
            expand_operator_search_path, expand_search_path_inst, postgres_creation_schema,
        },
        type_system::{ArgumentBindingCollection, ExactFunction, FunctionParam},
    },
};

/// Resolved implementation bindings retained for an aggregate declaration.
#[derive(Clone, Debug)]
pub struct AggregateSupport {
    state: Option<TypeReference>,
    transition: Option<ExactFunction>,
    final_function: Option<ExactFunction>,
    combine: Option<ExactFunction>,
    sort_operator: Option<OperatorName>,
}

impl AggregateSupport {
    /// Retained aggregate state binding.
    #[must_use]
    pub const fn state(&self) -> Option<&TypeReference> {
        self.state.as_ref()
    }

    /// Retained aggregate transition binding.
    #[must_use]
    pub const fn transition(&self) -> Option<&ExactFunction> {
        self.transition.as_ref()
    }

    /// Retained aggregate final function binding.
    #[must_use]
    pub const fn final_function(&self) -> Option<&ExactFunction> {
        self.final_function.as_ref()
    }

    /// Retained aggregate combine binding.
    #[must_use]
    pub const fn combine(&self) -> Option<&ExactFunction> {
        self.combine.as_ref()
    }

    /// Retained aggregate sort operator binding.
    #[must_use]
    pub const fn sort_operator(&self) -> Option<&OperatorName> {
        self.sort_operator.as_ref()
    }

    pub(super) fn visit_references(
        &self,
        visitor: &mut impl SemanticVisitor,
    ) -> Result<(), AnalysisError> {
        if let Some(state) = &self.state {
            visitor.schema_type(state)?;
        }
        for function in [&self.transition, &self.final_function, &self.combine]
            .into_iter()
            .flatten()
        {
            visitor.schema_function(function.name())?;
        }
        Ok(())
    }
}

impl CreateFunction {
    /// Implementation bindings, when retained by the catalog.
    #[must_use]
    pub fn aggregate_support(&self) -> Option<&AggregateSupport> {
        self.aggregate_support.as_deref()
    }

    pub(crate) fn from_aggregate(
        ast: &CreateAggregate,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let Some(parameters) = ast.ordinary_parameters() else {
            todo!("unsupported CREATE AGGREGATE argument form");
        };
        if parameters.is_empty()
            || parameters
                .iter()
                .any(|parameter| !matches!(parameter.mode(), ParameterMode::In))
            || ast.options().iter().any(|option| {
                !matches!(
                    option.key(),
                    "stype"
                        | "sfunc"
                        | "finalfunc"
                        | "combinefunc"
                        | "sortop"
                        | "initcond"
                        | "parallel"
                )
            })
        {
            todo!("unsupported CREATE AGGREGATE form");
        }
        let name = FullName::from_ast_name(ast.name())?;
        let mut outcome = FunctionDeclarationOutcome::default();
        let name = match postgres_creation_schema(context, name.schema()) {
            Some(schema) => name.replace_schema(&schema),
            None => {
                outcome.reject(
                    &name,
                    "no existing target schema for aggregate".to_owned(),
                    context,
                )?;
                name
            }
        };
        let params = parameters
            .iter()
            .map(|param| FunctionParam::from_ast(param, context))
            .collect::<Result<Vec<_>, _>>()?;
        let inputs = params
            .iter()
            .map(|param| param.get_type().cloned())
            .collect::<Vec<_>>();
        let state = if let Some(option) =
            ast.options().iter().find(|option| option.key() == "stype")
            && let Some(AggregateOptionValue::Type(ty)) = option.value()
        {
            context.resolve_bound_type(&TypeReference::from_ast(ty)?)
        } else {
            None
        };
        let bindings = AggregateSupport {
            state: state.clone(),
            transition: None,
            final_function: None,
            combine: None,
            sort_operator: None,
        };
        let result = state.clone();
        if state.is_none() || inputs.iter().any(Option::is_none) {
            outcome.reject(
                &name,
                "aggregate input or state type is missing or unresolved".to_owned(),
                context,
            )?;
        }
        if !ast.options().iter().any(|option| option.key() == "sfunc") {
            outcome.reject(
                &name,
                "aggregate transition function is required".to_owned(),
                context,
            )?;
        }
        let mut analysis = AggregateOptions {
            name: &name,
            inputs: &inputs,
            outcome: &mut outcome,
            bindings,
            result,
            parallel_safety: None,
        };
        analysis.apply(ast.options(), context)?;
        let AggregateOptions {
            bindings,
            result,
            parallel_safety,
            ..
        } = analysis;
        let overload = OverloadVariant::new(&result, &params, false, false);
        let mut definition = Self::new(&name, &FunctionOverloadCollection::new(&[overload]), &None)
            .with_replace(ast.replace());
        definition.set_builtin_properties(true, false);
        definition.parallel_safety = parallel_safety;
        definition.source = context.get_source_path_with_span().cloned();
        if matches!(outcome, FunctionDeclarationOutcome::Applicable(_))
            && let Some(conflict) = definition.declaration_conflict(context)
        {
            outcome = FunctionDeclarationOutcome::Rejected(
                "aggregate signature conflicts with an existing routine".to_owned(),
            );
            context.report_analysis_problem(conflict)?;
        }
        definition.aggregate_support = Some(Box::new(bindings));
        definition.outcome = outcome;
        Ok(definition)
    }
}

struct AggregateOptions<'a> {
    name: &'a FullName,
    inputs: &'a [Option<TypeReference>],
    outcome: &'a mut FunctionDeclarationOutcome,
    bindings: AggregateSupport,
    result: Option<TypeReference>,
    parallel_safety: Option<ParallelSafety>,
}

impl AggregateOptions<'_> {
    fn apply(
        &mut self,
        options: &[AggregateOption],
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let mut seen = std::collections::HashSet::new();
        for option in options {
            if !seen.insert(option.key()) {
                self.outcome.reject(
                    self.name,
                    format!("duplicate aggregate option {}", option.key()),
                    context,
                )?;
            }
            match option.key() {
                "sfunc" | "combinefunc" | "finalfunc" => self.bind_function(option, context)?,
                "sortop" => self.bind_sort_operator(option, context)?,
                "parallel" => self.set_parallel_safety(option, context)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn bind_function(
        &mut self,
        option: &AggregateOption,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let mut arguments = vec![self.bindings.state.clone()];
        match option.key() {
            "sfunc" => arguments.extend(self.inputs.iter().cloned()),
            "combinefunc" => arguments.push(self.bindings.state.clone()),
            _ => {}
        }
        if arguments.iter().all(Option::is_some) {
            let resolved = support_function(option, &arguments, context)?;
            let return_type = match &resolved {
                Some(function) => function.overload().ret_type().clone(),
                None => None,
            };
            if return_type.is_none()
                || (option.key() != "finalfunc"
                    && !context.same_catalog_signature(
                        std::slice::from_ref(&return_type),
                        std::slice::from_ref(&self.bindings.state),
                    ))
            {
                self.outcome.reject(
                    self.name,
                    format!("invalid aggregate support function for {}", option.key()),
                    context,
                )?;
            }
            match option.key() {
                "finalfunc" => {
                    self.result = return_type;
                    self.bindings.final_function = resolved;
                }
                "sfunc" => self.bindings.transition = resolved,
                _ => self.bindings.combine = resolved,
            }
        }
        Ok(())
    }

    fn bind_sort_operator(
        &mut self,
        option: &AggregateOption,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if let [Some(input)] = self.inputs {
            self.bindings.sort_operator = resolve_sort_operator(option, input, context);
            if self.bindings.sort_operator.is_none() {
                self.outcome.reject(
                    self.name,
                    "unresolved aggregate sort operator".to_owned(),
                    context,
                )?;
            }
        } else {
            self.outcome.reject(
                self.name,
                "aggregate sort operator requires one input".to_owned(),
                context,
            )?;
        }
        Ok(())
    }

    fn set_parallel_safety(
        &mut self,
        option: &AggregateOption,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.parallel_safety = match option_name(option).as_ref().map(|name| name.parts()) {
            Some([mode]) if mode == "safe" => Some(ParallelSafety::Safe),
            Some([mode]) if mode == "restricted" => Some(ParallelSafety::Restricted),
            Some([mode]) if mode == "unsafe" => Some(ParallelSafety::Unsafe),
            _ => None,
        };
        if self.parallel_safety.is_none() {
            self.outcome.reject(
                self.name,
                "invalid aggregate PARALLEL mode".to_owned(),
                context,
            )?;
        }
        Ok(())
    }
}

fn option_name(option: &AggregateOption) -> Option<Name> {
    match option.value() {
        Some(AggregateOptionValue::Name(name)) => Some(name.clone()),
        Some(AggregateOptionValue::Literal(Literal::String(name))) => Some(Name::local(name)),
        _ => None,
    }
}

fn support_function(
    option: &AggregateOption,
    arguments: &[Option<TypeReference>],
    context: &impl ParseContext,
) -> Result<Option<ExactFunction>, AnalysisError> {
    let name = option_name(option)
        .as_ref()
        .map(FullName::from_ast_name)
        .transpose()?;
    let Some(name) = name else {
        return Ok(None);
    };
    let resolved = match context.find_exact_function(&name, arguments) {
        Some(function) => Some(function),
        None => binary_coercible_support_function(&name, arguments, context),
    };
    Ok(resolved.filter(|function| {
        !context.function_returns_set(function.name(), function.overload())
            && !context
                .routine_definitions(function.name())
                .iter()
                .any(|definition| {
                    definition.catalog_aggregate()
                        && definition
                            .overloads()
                            .contains_instantiation(function.overload(), context)
                })
    }))
}

fn resolve_sort_operator(
    option: &AggregateOption,
    input: &TypeReference,
    context: &impl ParseContext,
) -> Option<OperatorName> {
    let operator = OperatorName::from_ast_name(&option_name(option)?).ok()?;
    expand_operator_search_path(context, &operator, |candidate| {
        context
            .get_operator_op(candidate, OperatorKind::Binary)
            .filter(|definition| definition.has_operands(Some(input), Some(input)))
            .map(|_| candidate.clone())
    })
}

fn binary_coercible_support_function(
    name: &FullName,
    arguments: &[Option<TypeReference>],
    context: &impl ParseContext,
) -> Option<ExactFunction> {
    let mut supplied = ArgumentBindingCollection::default();
    for ty in arguments {
        supplied.push(ty.clone());
    }
    expand_search_path_inst(context, name, |qualified| {
        let candidates: Vec<_> = context
            .get_function_impl(qualified)?
            .iter()
            .filter(|candidate| {
                !candidate.is_variadic() && candidate.identity_arguments().len() == arguments.len()
            })
            .cloned()
            .collect();
        let resolved =
            FunctionOverloadCollection::new(&candidates).resolve_in_context(context, &supplied)?;
        let compatible = arguments
            .iter()
            .zip(resolved.declaration_arguments().iter())
            .all(|(source, target)| {
                source
                    .as_ref()
                    .zip(target.as_ref())
                    .is_some_and(|(source, target)| source.is_binary_coercible_to(target, context))
            });
        if compatible {
            Some(ExactFunction::new(
                qualified,
                &resolved,
                resolved
                    .routine_id()
                    .expect("catalog overload has no routine ID"),
            ))
        } else {
            None
        }
    })
}

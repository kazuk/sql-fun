#[cfg(test)]
mod tests;

use crate::{
    context::{BaseParseContext, ParseContext, RoutineId},
    names::{ColumnName, FullName},
    sem::{
        ColumnCollection, CommonType, ExactFunction, OverloadVariant, PgBuiltInType, TypeReference,
        overload_rank::OverloadRank,
        parameter_resolution::Signature,
        problem::CallArgumentProblem,
        type_system::{
            ArgumentBindingCollection, CommonInferContext, SimpleInferContext, TypeError,
            func_params::ParameterBindResult,
        },
    },
};

/// function overload variants defined in same name
#[derive(Debug, Clone, Default)]
pub struct FunctionOverloadCollection {
    overloads: Vec<OverloadVariant>,
}

pub(crate) enum SelectionFailure {
    Missing,
    Ambiguous,
}

pub(crate) struct CallSelection {
    index: usize,
    overload: OverloadVariant,
    common_inputs: Vec<bool>,
}

impl CallSelection {
    pub(crate) const fn index(&self) -> usize {
        self.index
    }

    pub(crate) const fn overload(&self) -> &OverloadVariant {
        &self.overload
    }

    pub(crate) fn common_inputs(&self) -> &[bool] {
        &self.common_inputs
    }
}

impl<'a> IntoIterator for &'a FunctionOverloadCollection {
    type Item = &'a OverloadVariant;
    type IntoIter = std::slice::Iter<'a, OverloadVariant>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl FunctionOverloadCollection {
    pub(crate) fn same_first_identity_signature(&self, other: &Self) -> bool {
        self.get_at(0).map(OverloadVariant::identity_arguments)
            == other.get_at(0).map(OverloadVariant::identity_arguments)
    }

    /// Report a specific binding cause only when every candidate agrees.
    /// A bindable candidate suppresses binding diagnostics even if its types fail.
    pub(crate) fn binding_problem(
        &self,
        arguments: &ArgumentBindingCollection,
    ) -> Option<CallArgumentProblem> {
        let problems: Vec<_> = self
            .overloads
            .iter()
            .map(|overload| match arguments.supplied_parameters(overload) {
                Err(TypeError::UnknownArgumentName(name)) => {
                    Some(CallArgumentProblem::unknown_name(&name))
                }
                Err(TypeError::ArgumentAssignedTwice(name)) => {
                    Some(CallArgumentProblem::assigned_twice(&name))
                }
                Err(TypeError::BindFailed(parameter)) => Some(
                    CallArgumentProblem::missing_required(parameter.name().map(String::as_str)),
                ),
                _ => None,
            })
            .collect();
        let first = problems.first()?.as_ref()?;
        if problems
            .iter()
            .all(|problem| problem.as_ref() == Some(first))
        {
            Some(first.clone())
        } else {
            None
        }
    }

    // Shared declaration result, without binding or selecting an overload.
    pub(crate) fn common_scalar_result(&self) -> Option<TypeReference> {
        let result = self.overloads.first()?.scaler_ret_type()?;
        if result.is_simple_infer_arg() || result.is_common_infer_arg() {
            return None;
        }
        if self
            .overloads
            .iter()
            .all(|overload| overload.scaler_ret_type().as_ref() == Some(&result))
        {
            Some(result)
        } else {
            None
        }
    }

    pub(crate) fn returns_set(
        &self,
        context: &impl BaseParseContext,
        name: &FullName,
    ) -> Option<bool> {
        let first = context.function_returns_set(name, self.overloads.first()?);
        if self
            .overloads
            .iter()
            .all(|overload| context.function_returns_set(name, overload) == first)
        {
            Some(first)
        } else {
            None
        }
    }

    pub(crate) fn view_row_properties(
        &self,
        name: &FullName,
        preserves_rows: bool,
    ) -> Vec<((FullName, OverloadVariant), bool)> {
        self.overloads
            .iter()
            .map(|overload| ((name.clone(), overload.clone()), preserves_rows))
            .collect()
    }

    pub(crate) fn record_definition_requirement(&self) -> Option<bool> {
        let requirement = self.overloads.first()?.requires_record_definition();
        if self
            .overloads
            .iter()
            .all(|overload| overload.requires_record_definition() == requirement)
        {
            Some(requirement)
        } else {
            None
        }
    }

    pub(crate) fn into_snapshot(self) -> Vec<OverloadVariant> {
        self.overloads
    }
    /// create new instance
    #[must_use]
    pub fn new(overloads: &[OverloadVariant]) -> Self {
        Self {
            overloads: overloads.to_vec(),
        }
    }

    pub(crate) fn with_routine_id(&self, id: RoutineId) -> Self {
        let overloads = self
            .overloads
            .iter()
            .cloned()
            .map(|overload| overload.with_routine_id(id))
            .collect();
        Self { overloads }
    }

    /// append item
    pub fn push(&mut self, overload: &OverloadVariant) {
        self.overloads.push(overload.clone());
    }

    /// number of items
    #[must_use]
    pub const fn len(&self) -> usize {
        self.overloads.len()
    }

    /// Returns true if empty
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.overloads.is_empty()
    }

    /// get item from index
    #[must_use]
    pub fn get_at(&self, index: usize) -> Option<&OverloadVariant> {
        self.overloads.get(index)
    }

    /// iterate items
    pub fn iter(&self) -> std::slice::Iter<'_, OverloadVariant> {
        self.overloads.iter()
    }

    /// get merged collection
    #[must_use]
    pub fn merged(mut self, mut other: Self) -> Self {
        self.overloads.append(&mut other.overloads);
        self
    }

    /// insert overload variants
    pub fn append_overloads(&mut self, variants: &[OverloadVariant]) {
        for variant in variants {
            self.overloads.push(variant.clone());
        }
    }

    /// insert overload variants
    pub fn append(&mut self, variants: &Self) {
        for variant in &variants.overloads {
            self.overloads.push(variant.clone());
        }
    }

    // Specialize a bound declaration; catalog property lookup can compare the
    // resulting signature without analyzing or ranking a new SQL call.
    fn specialize_simple(
        bind_result: &Vec<ParameterBindResult>,
        overload: &mut OverloadVariant,
        catalog: &impl BaseParseContext,
    ) -> Result<(), TypeError> {
        if overload
            .ret_type()
            .as_ref()
            .is_some_and(|ty| ty.is_any_range() || ty.is_any_multi_range())
        {
            return Err(TypeError::RangeInferenceUnavailable);
        }
        let mut simple_infer_context = SimpleInferContext::default();
        for param in bind_result {
            param.collect_simple(&mut simple_infer_context, catalog)?;
        }
        if simple_infer_context.is_require_infer() {
            let inferred_type = simple_infer_context.get_inference_result()?;
            overload.apply_simple_infer_result(&inferred_type);
        }
        Ok(())
    }

    fn infer_simple(
        bindings: &Vec<ParameterBindResult>,
        overload: &mut OverloadVariant,
        context: &impl ParseContext,
    ) -> Result<(), TypeError> {
        Self::specialize_simple(bindings, overload, context)
    }

    fn infer_common<TParseContext>(
        bind_result: &Vec<ParameterBindResult>,
        overload: &mut OverloadVariant,
        context: &TParseContext,
    ) -> Result<(), TypeError>
    where
        TParseContext: ParseContext,
    {
        if overload
            .ret_type()
            .as_ref()
            .is_some_and(|ty| ty.is_any_compatible_range() || ty.is_any_compatible_multi_range())
        {
            return Err(TypeError::RangeInferenceUnavailable);
        }
        let mut common_infer_context = CommonInferContext::default();
        for param in bind_result {
            param.collect_common(&mut common_infer_context, context)?;
        }
        if common_infer_context.is_require_infer() {
            let inferred_type = common_infer_context.infer_in_context(context)?;
            overload.apply_common_infer_result(&inferred_type);
        }
        Ok(())
    }

    /// Identify the declaration of an already-instantiated signature without
    /// resolving a new call. Catalog property lookups use this exact relation.
    pub(crate) fn contains_instantiation(
        &self,
        instantiated: &OverloadVariant,
        catalog: &impl BaseParseContext,
    ) -> bool {
        self.overloads
            .iter()
            .any(|declaration| declaration.matches_instantiation(instantiated, catalog))
    }

    // PostgreSQL prefers a non-variadic declaration over an expanded variadic
    // declaration with the same effective input signature in this collection.
    fn shadows_expanded_variadic(
        &self,
        overload: &OverloadVariant,
        bindings: &[ParameterBindResult],
        arguments: &ArgumentBindingCollection,
    ) -> bool {
        if !overload.is_variadic() || arguments.explicit_variadic() {
            return false;
        }
        let Some(inputs) = ParameterBindResult::constraint_inputs(bindings) else {
            return false;
        };
        self.overloads.iter().any(|other| {
            !other.is_variadic()
                && other.bind_args(arguments.clone()).is_ok_and(|bindings| {
                    ParameterBindResult::constraint_inputs(&bindings).as_ref() == Some(&inputs)
                })
        })
    }

    fn overload_rank(
        bindings: &[ParameterBindResult],
        literal_bindings: &[ParameterBindResult],
        declarations: &[ParameterBindResult],
        context: &impl ParseContext,
    ) -> Option<OverloadRank> {
        let mut rank = OverloadRank::default();
        for ((binding, literal), declaration) in
            std::iter::zip(bindings, literal_bindings).zip(declarations)
        {
            let binding = if declaration.uses_literal_type() {
                literal
            } else {
                binding
            };
            rank = rank + binding.overload_rank(context, declaration)?;
        }
        Some(rank)
    }

    /// resolve variant for parameter types
    pub fn resolve_overload<TParseContext>(
        &self,
        context: &mut TParseContext,
        arg_types: &ArgumentBindingCollection,
    ) -> Option<OverloadVariant>
    where
        TParseContext: ParseContext,
    {
        self.resolve_in_context(context, arg_types)
    }

    pub(crate) fn resolve_in_context<TContext: ParseContext>(
        &self,
        context: &TContext,
        arg_types: &ArgumentBindingCollection,
    ) -> Option<OverloadVariant> {
        self.resolve_in_context_with_common_inputs(context, arg_types)
            .map(|(overload, _)| overload)
    }

    pub(crate) fn resolve_in_context_with_common_inputs<TContext: ParseContext>(
        &self,
        context: &TContext,
        arg_types: &ArgumentBindingCollection,
    ) -> Option<(OverloadVariant, Vec<bool>)> {
        let selected = self.select_call(context, arg_types).ok()?;
        Some((selected.overload, selected.common_inputs))
    }

    /// Retain the declaration index for callers that track provenance across schemas.
    /// A tie is distinct from the absence of a compatible declaration.
    pub(crate) fn select_call(
        &self,
        context: &impl ParseContext,
        arg_types: &ArgumentBindingCollection,
    ) -> Result<CallSelection, SelectionFailure> {
        let candidates: Vec<_> = self
            .overloads
            .iter()
            .enumerate()
            .filter_map(|(index, declaration)| {
                self.rank_call(context, arg_types, index, declaration)
            })
            .collect();
        let best = candidates
            .iter()
            .map(|(_, rank)| *rank)
            .max()
            .ok_or(SelectionFailure::Missing)?;
        let winners: Vec<_> = candidates
            .into_iter()
            .filter(|(_, rank)| *rank == best)
            .map(|(candidate, _)| candidate)
            .collect();
        let mut selected = self.select_unknown_strings(context, arg_types, winners)?;
        selected
            .overload
            .retain_declaration(&self.overloads[selected.index]);
        Ok(selected)
    }

    fn select_unknown_strings(
        &self,
        context: &impl ParseContext,
        arguments: &ArgumentBindingCollection,
        mut candidates: Vec<CallSelection>,
    ) -> Result<CallSelection, SelectionFailure> {
        if candidates.len() == 1 {
            return candidates.pop().ok_or(SelectionFailure::Missing);
        }
        let positions: Vec<_> = arguments.unknown_string_positions().collect();
        if positions.is_empty() {
            return Err(SelectionFailure::Ambiguous);
        }
        let mut categories = vec![Vec::new(); positions.len()];
        for candidate in &candidates {
            let bindings = self.overloads[candidate.index]
                .bind_args(arguments.clone())
                .map_err(|_| SelectionFailure::Ambiguous)?;
            let inputs = ParameterBindResult::constraint_inputs(&bindings)
                .ok_or(SelectionFailure::Ambiguous)?;
            for (&position, facts) in positions.iter().zip(&mut categories) {
                let target = inputs.get(position).ok_or(SelectionFailure::Ambiguous)?;
                facts.push(Self::declared_category(context, target));
            }
        }
        // Determine every position from the same tied set. Filtering early
        // would let one argument hide a conflicting preference at another.
        let mut keep = vec![true; candidates.len()];
        for facts in &categories {
            Self::filter_unknown_position(facts, &mut keep)?;
        }
        let mut winners = candidates.into_iter().zip(keep).filter(|(_, keep)| *keep);
        let (winner, _) = winners.next().ok_or(SelectionFailure::Ambiguous)?;
        if winners.next().is_some() {
            return Err(SelectionFailure::Ambiguous);
        }
        Ok(winner)
    }

    fn declared_category(
        context: &impl ParseContext,
        target: &TypeReference,
    ) -> Option<(char, bool)> {
        if target.same_catalog_type(&PgBuiltInType::text(), context) {
            Some(('S', true))
        } else {
            CommonType::category(context, target).ok()
        }
    }

    fn filter_unknown_position(
        facts: &[Option<(char, bool)>],
        keep: &mut [bool],
    ) -> Result<(), SelectionFailure> {
        let category = if facts.iter().flatten().any(|(category, _)| *category == 'S') {
            'S'
        } else {
            let (first, _) = facts[0].ok_or(SelectionFailure::Ambiguous)?;
            if facts
                .iter()
                .any(|fact| fact.is_none_or(|(category, _)| category != first))
            {
                return Err(SelectionFailure::Ambiguous);
            }
            first
        };
        let preferred = facts.contains(&Some((category, true)));
        for (keep, fact) in keep.iter_mut().zip(facts) {
            *keep &= fact.is_some_and(|(actual, is_preferred)| {
                actual == category && (!preferred || is_preferred)
            });
        }
        Ok(())
    }

    fn rank_call(
        &self,
        context: &impl ParseContext,
        arg_types: &ArgumentBindingCollection,
        index: usize,
        declaration: &OverloadVariant,
    ) -> Option<(CallSelection, OverloadRank)> {
        let mut overload = declaration.clone();
        if !arg_types.valid_explicit_arrays(context, &overload) {
            return None;
        }
        let declared = overload.bind_args(arg_types.clone()).ok()?;
        if self.shadows_expanded_variadic(&overload, &declared, arg_types) {
            return None;
        }
        Self::infer_simple(&declared, &mut overload, context).ok()?;
        let common = overload.bind_args(arg_types.common_literal_types()).ok()?;
        Self::infer_common(&common, &mut overload, context).ok()?;

        // Rank the inferred signature against both supplied and literal types.
        let bindings = overload.bind_args(arg_types.clone()).ok()?;
        let literals = overload
            .bind_args(arg_types.common_literal_rank_types())
            .ok()?;
        let rank = Self::overload_rank(&bindings, &literals, &declared, context)?;
        let selection = CallSelection {
            index,
            overload,
            common_inputs: ParameterBindResult::common_inputs(&declared),
        };
        Some((selection, rank))
    }
}

impl FunctionOverloadCollection {
    pub(crate) fn call_signatures(
        &self,
        catalog: &impl ParseContext,
        arguments: &ArgumentBindingCollection,
    ) -> Vec<Signature> {
        self.routine_signatures(catalog, arguments, |_| true)
    }

    pub(crate) fn routine_signatures(
        &self,
        catalog: &impl ParseContext,
        arguments: &ArgumentBindingCollection,
        callable: impl Fn(usize) -> bool,
    ) -> Vec<Signature> {
        let mut signatures = Vec::new();
        for (index, overload) in self.overloads.iter().enumerate() {
            let mut overload = overload.clone();
            let Ok(bindings) = overload.bind_args(arguments.clone()) else {
                continue;
            };
            if self.shadows_expanded_variadic(&overload, &bindings, arguments) {
                continue;
            }
            let declared_bindings = bindings;
            if Self::infer_simple(&declared_bindings, &mut overload, catalog).is_err() {
                continue;
            }
            if arguments.types().any(|ty| ty.is_none()) {
                let Some(inputs) = ParameterBindResult::constraint_inputs(&declared_bindings)
                else {
                    continue;
                };
                if let Some(result) = overload.scaler_ret_type()
                    && let Some(template) =
                        Signature::compatible_function_template(&inputs, &result)
                {
                    signatures.push(template.with_rank_only(!callable(index)));
                    continue;
                }
            }
            if Self::infer_common(&declared_bindings, &mut overload, catalog).is_err() {
                continue;
            }
            let Ok(bindings) = overload.bind_args(arguments.clone()) else {
                continue;
            };
            if let Some(signature) = overload.parameter_signature(
                &bindings,
                &declared_bindings,
                arguments.has_call_notation(),
            ) {
                let signature = signature.with_rank_only(!callable(index));
                signatures.push(if arguments.has_call_notation() {
                    signature.with_simple_identity()
                } else {
                    signature
                });
            }
        }
        signatures
    }
}

impl OverloadVariant {
    fn matches_instantiation(&self, instantiated: &Self, catalog: &impl BaseParseContext) -> bool {
        let mut specialized = self.clone();
        let arguments = instantiated
            .input_bindings()
            .with_explicit_variadic(self.is_variadic());
        let Ok(bindings) = self.bind_args(arguments) else {
            return false;
        };
        if FunctionOverloadCollection::specialize_simple(&bindings, &mut specialized, catalog)
            .is_err()
        {
            return false;
        }
        let mut common = CommonInferContext::default();
        for binding in &bindings {
            if binding.collect_common(&mut common, catalog).is_err() {
                return false;
            }
        }
        if common.is_require_infer() {
            let Some(element) = common.instantiated_element() else {
                return false;
            };
            specialized.apply_common_infer_result(&element);
        }
        &specialized == instantiated
    }

    fn parameter_signature(
        &self,
        bindings: &[ParameterBindResult],
        declarations: &[ParameterBindResult],
        allow_template: bool,
    ) -> Option<Signature> {
        let inputs = ParameterBindResult::constraint_inputs(bindings)?;
        let declared_inputs = ParameterBindResult::constraint_inputs(declarations)?;
        let signature = Signature::new_function(
            &inputs,
            &declared_inputs,
            &ParameterBindResult::unrestricted_inputs(bindings),
            self.ret_type.as_ref()?,
        );
        if signature.is_some() {
            signature
        } else if allow_template {
            Signature::simple_function_template(&inputs, &declared_inputs, self.ret_type.as_ref()?)
        } else {
            None
        }
    }
}

impl FunctionOverloadCollection {
    pub(crate) fn column_signatures(
        &self,
        context: &impl ParseContext,
        arguments: &ArgumentBindingCollection,
        scalar_name: &ColumnName,
        column: &ColumnName,
    ) -> Vec<Signature> {
        let overloads: Vec<_> = self
            .overloads
            .iter()
            .filter_map(|overload| {
                let columns = overload.table_function_output_columns(context, scalar_name);
                let ty = columns.get_column_def(column)?.get_type_cloned()?;
                let mut projection = overload.clone();
                projection.ret_type = Some(ty);
                Some(projection)
            })
            .collect();
        Self::new(&overloads).call_signatures(context, arguments)
    }

    pub(crate) fn common_table_output(
        &self,
        context: &impl ParseContext,
        name: &ColumnName,
    ) -> Option<ColumnCollection> {
        ColumnCollection::common_function_shape(
            &self
                .overloads
                .iter()
                .map(|overload| overload.table_function_output_columns(context, name))
                .collect::<Vec<_>>(),
        )
    }
}

impl FunctionOverloadCollection {
    pub(crate) fn explicit_array_positions(
        &self,
        arguments: &ArgumentBindingCollection,
    ) -> Vec<usize> {
        let mut intersection: Option<Vec<usize>> = None;
        for overload in &self.overloads {
            if let Some(positions) = arguments.explicit_array_positions(overload) {
                if let Some(previous) = &mut intersection {
                    previous.retain(|position| positions.contains(position));
                } else {
                    intersection = Some(positions);
                }
            }
        }
        intersection.unwrap_or_default()
    }
}

impl FunctionOverloadCollection {
    pub(crate) fn exact_function(
        &self,
        name: &FullName,
        matches: impl Fn(&[Option<TypeReference>]) -> bool,
    ) -> Option<ExactFunction> {
        self.into_iter()
            .find(|overload| matches(&overload.identity_arguments()))
            .map(|overload| {
                ExactFunction::new(
                    name,
                    overload,
                    overload
                        .routine_id()
                        .expect("catalog overload has no routine ID"),
                )
            })
    }
}

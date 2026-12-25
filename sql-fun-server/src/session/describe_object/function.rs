//! Project the exact routine overload selected by the shared resolver.

use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_object::{
            DescribeTarget, privilege, reference, retained_location, retained_subset,
            type_reference,
        },
        describe_resolution::ResolvedRoutine,
        resource_id::routine_id,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeAggregateAttributes, DescribeAggregateSupport, DescribeFunctionAttributes,
    DescribeFunctionColumn, DescribeFunctionMode, DescribeFunctionParallelSafety,
    DescribeFunctionParameter, DescribeFunctionVolatility, DescribeLocation, DescribeMetadata,
    DescribePrivilegeDeclaration, DescribeProcedureAttributes, DescribeReference,
    DescribeTypeReference, ListObjectKind,
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{ExactFunction, FunctionParam, FunctionVolatility, OwnershipIdentity, ParallelSafety},
};

struct RoutineTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    routine: &'a ResolvedRoutine,
}

impl<'a> RoutineTarget<'a> {
    const fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        routine: &'a ResolvedRoutine,
    ) -> Self {
        Self {
            catalog,
            name,
            routine,
        }
    }

    fn return_type(&self) -> Option<DescribeTypeReference> {
        self.routine
            .overload()
            .ret_type()
            .as_ref()
            .map(|ty| type_reference(self.catalog, ty, None))
    }

    fn parallel(&self) -> Option<DescribeFunctionParallelSafety> {
        self.routine
            .definition()
            .parallel_safety()
            .map(|value| match value {
                ParallelSafety::Safe => DescribeFunctionParallelSafety::Safe,
                ParallelSafety::Restricted => DescribeFunctionParallelSafety::Restricted,
                ParallelSafety::Unsafe => DescribeFunctionParallelSafety::Unsafe,
            })
    }

    fn language(&self) -> Option<String> {
        let lookup = self.routine.definition().language()?;
        Some(lookup.identity()?.catalog_name(self.catalog)?.to_string())
    }

    fn owner(&self) -> Option<String> {
        if let Some(owner) = self.routine.definition().owner() {
            owner.name().or(owner.session_keyword()).map(str::to_owned)
        } else {
            None
        }
    }

    fn privileges(&self) -> Vec<DescribePrivilegeDeclaration> {
        self.routine
            .definition()
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect()
    }

    fn identity(&self) -> DependencyIdentity {
        let identity = OwnershipIdentity::with_arguments(
            self.routine.definition().object_kind(),
            self.name,
            &self.routine.overload().identity_arguments(),
        );
        DependencyIdentity::Routine(identity.into())
    }

    fn parameter(&self, param: &FunctionParam) -> DescribeFunctionParameter {
        let mode = match param {
            FunctionParam::In(_) => DescribeFunctionMode::In,
            FunctionParam::Out(_) => DescribeFunctionMode::Out,
            FunctionParam::InOut(_) => DescribeFunctionMode::InOut,
            FunctionParam::Variadic(_) => DescribeFunctionMode::Variadic,
            FunctionParam::Table(_) => DescribeFunctionMode::Table,
        };
        DescribeFunctionParameter::new(
            param.name().cloned(),
            mode,
            param
                .get_type()
                .map(|ty| type_reference(self.catalog, ty, None)),
            param.default_expression().is_some(),
        )
    }

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        let Some(source) = self.routine.definition().source() else {
            return DescribeMetadata::NotRetained;
        };
        retained_location(source).map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        // Only the parallel change history is exposed by the catalog.
        retained_subset(
            self.routine
                .definition()
                .parallel_changes()
                .iter()
                .filter_map(|change| retained_location(change.source()?))
                .collect(),
        )
    }

    fn children(&self) -> DescribeMetadata<Vec<DescribeFunctionParameter>> {
        DescribeMetadata::Present(
            self.routine
                .overload()
                .params()
                .iter()
                .map(|p| self.parameter(p))
                .collect(),
        )
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        retained_subset(
            self.catalog
                .direct_dependencies(&self.identity())
                .iter()
                .filter_map(|edge| reference(self.catalog, edge.target()))
                .collect(),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        retained_subset(
            self.catalog
                .direct_dependents(&self.identity())
                .iter()
                .filter_map(|edge| reference(self.catalog, edge.dependent()))
                .collect(),
        )
    }
}

pub(super) struct ProcedureTarget<'a>(RoutineTarget<'a>);

impl<'a> ProcedureTarget<'a> {
    pub(super) const fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        routine: &'a ResolvedRoutine,
    ) -> Self {
        Self(RoutineTarget::new(catalog, name, routine))
    }
}

impl DescribeTarget for ProcedureTarget<'_> {
    type Attributes = DescribeProcedureAttributes;
    type Children = Vec<DescribeFunctionParameter>;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        self.0.creation()
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        Ok(DescribeMetadata::Partial(DescribeProcedureAttributes::new(
            self.0.name.to_string(),
            self.0.language(),
            self.0.owner(),
            self.0.privileges(),
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(self.0.children())
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependencies()
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependents()
    }
}

pub(super) struct FunctionTarget<'a>(RoutineTarget<'a>);

impl<'a> FunctionTarget<'a> {
    pub(super) const fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        routine: &'a ResolvedRoutine,
    ) -> Self {
        Self(RoutineTarget::new(catalog, name, routine))
    }

    fn result_columns(&self) -> Option<Vec<DescribeFunctionColumn>> {
        let outputs = self.0.routine.overload().returning_table();
        let columns = if outputs.is_empty() {
            self.0.routine.definition().result_columns()?
        } else {
            &outputs
        };
        Some(
            columns
                .columns()
                .map(|column| {
                    let name = column.name().as_ref().map(|name| name.as_str().to_owned());
                    let data_type = column
                        .get_type()
                        .map(|ty| type_reference(self.0.catalog, ty, column.requested_type()));
                    DescribeFunctionColumn::new(name, data_type)
                })
                .collect(),
        )
    }
}

impl DescribeTarget for FunctionTarget<'_> {
    type Attributes = DescribeFunctionAttributes;
    type Children = Vec<DescribeFunctionParameter>;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        self.0.creation()
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        self.0.alterations()
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let definition = self.0.routine.definition();
        let overload = self.0.routine.overload();
        let volatility = definition.volatility().map(|value| match value {
            FunctionVolatility::Immutable => DescribeFunctionVolatility::Immutable,
            FunctionVolatility::Stable => DescribeFunctionVolatility::Stable,
            FunctionVolatility::Volatile => DescribeFunctionVolatility::Volatile,
        });
        // The catalog does not retain the complete set of declaration options.
        Ok(DescribeMetadata::Partial(DescribeFunctionAttributes::new(
            self.0.name.to_string(),
            self.0.return_type(),
            self.result_columns(),
            overload.is_strict(),
            overload.returns_not_null(),
            definition.catalog_returns_set(),
            volatility,
            self.0.parallel(),
            self.0.language(),
            self.0.owner(),
            self.0.privileges(),
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(self.0.children())
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependencies()
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependents()
    }
}

pub(super) struct AggregateTarget<'a>(RoutineTarget<'a>);

impl<'a> AggregateTarget<'a> {
    pub(super) const fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        routine: &'a ResolvedRoutine,
    ) -> Self {
        Self(RoutineTarget::new(catalog, name, routine))
    }

    fn support(&self) -> DescribeMetadata<DescribeAggregateSupport> {
        let Some(support) = self.0.routine.definition().aggregate_support() else {
            return DescribeMetadata::NotRetained;
        };
        let catalog = self.0.catalog;
        let mut complete = true;
        let mut id = |binding: Option<&ExactFunction>| {
            let function = binding?;
            let arguments = function.overload().declaration_arguments();
            let Some(declaration) = catalog.find_exact_function(function.name(), &arguments) else {
                complete = false;
                return None;
            };
            let overload = declaration.overload();
            Some(routine_id(
                ListObjectKind::Function,
                declaration.name(),
                overload.params(),
                overload.ret_type().as_ref(),
                catalog,
            ))
        };
        let bindings = DescribeAggregateSupport::new(
            support.state().map(|ty| type_reference(catalog, ty, None)),
            id(support.transition()),
            id(support.final_function()),
            id(support.combine()),
            support.sort_operator().map(ToString::to_string),
        );
        if complete {
            DescribeMetadata::Present(bindings)
        } else {
            DescribeMetadata::Partial(bindings)
        }
    }
}

impl DescribeTarget for AggregateTarget<'_> {
    type Attributes = DescribeAggregateAttributes;
    type Children = Vec<DescribeFunctionParameter>;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        self.0.creation()
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        self.0.alterations()
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let routine = &self.0;
        // The catalog does not retain INITCOND.
        Ok(DescribeMetadata::Partial(DescribeAggregateAttributes::new(
            routine.name.to_string(),
            routine.return_type(),
            routine.parallel(),
            routine.owner(),
            routine.privileges(),
            self.support(),
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(self.0.children())
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependencies()
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependents()
    }
}

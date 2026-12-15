//! Project the exact function or aggregate overload selected by the shared resolver.

use crate::session::describe_object::{
    DescribeTarget, privilege, reference, retained_location, retained_subset, type_reference,
};
use crate::session::resource_id::routine_id;
use crate::{json_rpc::JsonRpcError, session::describe_resolution::ResolvedRoutine};
use ::sql_fun_server_api::payloads::{
    DescribeAggregateAttributes, DescribeAggregateSupport, DescribeFunctionAttributes,
    DescribeFunctionColumn, DescribeFunctionMode, DescribeFunctionParallelSafety,
    DescribeFunctionParameter, DescribeFunctionVolatility, DescribeLocation, DescribeMetadata,
    DescribePrivilegeDeclaration, DescribeReference, DescribeTypeReference, ListObjectKind,
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{ExactFunction, FunctionParam, FunctionVolatility, OwnershipIdentity, ParallelSafety},
};

pub(super) struct FunctionTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    routine: &'a ResolvedRoutine,
}

impl<'a> FunctionTarget<'a> {
    pub(super) const fn new(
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

    fn result_columns(&self) -> Option<Vec<DescribeFunctionColumn>> {
        let outputs = self.routine.overload().returning_table();
        let columns = if outputs.is_empty() {
            self.routine.definition().result_columns()?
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
                        .map(|ty| type_reference(self.catalog, ty, column.requested_type()));
                    DescribeFunctionColumn::new(name, data_type)
                })
                .collect(),
        )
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
}

impl DescribeTarget for FunctionTarget<'_> {
    type Attributes = DescribeFunctionAttributes;
    type Children = Vec<DescribeFunctionParameter>;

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

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let definition = self.routine.definition();
        let overload = self.routine.overload();
        let volatility = definition.volatility().map(|value| match value {
            FunctionVolatility::Immutable => DescribeFunctionVolatility::Immutable,
            FunctionVolatility::Stable => DescribeFunctionVolatility::Stable,
            FunctionVolatility::Volatile => DescribeFunctionVolatility::Volatile,
        });
        let language = if let Some(lookup) = definition.language() {
            lookup.identity().map(|id| id.name().to_string())
        } else {
            None
        };
        // The catalog does not retain the complete set of declaration options.
        Ok(DescribeMetadata::Partial(DescribeFunctionAttributes::new(
            self.name.to_string(),
            self.return_type(),
            self.result_columns(),
            overload.is_strict(),
            overload.returns_not_null(),
            definition.catalog_returns_set(),
            volatility,
            self.parallel(),
            language,
            self.owner(),
            self.privileges(),
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Present(
            self.routine
                .overload()
                .params()
                .iter()
                .map(|p| self.parameter(p))
                .collect(),
        ))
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

pub(super) struct AggregateTarget<'a>(FunctionTarget<'a>);

impl<'a> AggregateTarget<'a> {
    pub(super) const fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        routine: &'a ResolvedRoutine,
    ) -> Self {
        Self(FunctionTarget::new(catalog, name, routine))
    }

    fn support(&self) -> DescribeMetadata<DescribeAggregateSupport> {
        let definition = self.0.routine.definition();
        if !definition.has_aggregate_support() {
            return DescribeMetadata::NotRetained;
        }
        let catalog = self.0.catalog;
        let id = |function: &ExactFunction| {
            let overload = function.overload();
            routine_id(
                ListObjectKind::Function,
                function.name(),
                overload.params(),
                overload.ret_type().as_ref(),
                catalog,
            )
        };
        DescribeMetadata::Present(DescribeAggregateSupport::new(
            definition
                .aggregate_state()
                .map(|ty| type_reference(catalog, ty, None)),
            definition.aggregate_transition().map(id),
            definition.aggregate_final_function().map(id),
            definition.aggregate_combine().map(id),
            definition
                .aggregate_sort_operator()
                .map(ToString::to_string),
        ))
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
        self.0.children()
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependencies()
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        self.0.dependents()
    }
}

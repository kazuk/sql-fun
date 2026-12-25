//! Project retained foreign data wrapper metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, related_references},
    session::resource_id::name_order,
};
use ::sql_fun_core::analysis_problem::FdwRoutineKind;
use ::sql_fun_server_api::payloads::{
    DescribeFdwOption, DescribeFdwRoutine, DescribeForeignDataWrapperAttributes, DescribeLocation,
    DescribeMetadata, DescribeReference,
};
use ::sql_fun_sqlast::context::{
    BaseParseContext,
    dependency::{DependencyEdge, DependencyIdentity},
};
use ::sql_fun_sqlast::sem::CreateForeignDataWrapper;

pub(super) struct ForeignDataWrapperTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    wrapper: &'a CreateForeignDataWrapper,
}

impl<'a> ForeignDataWrapperTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        wrapper: &'a CreateForeignDataWrapper,
    ) -> Option<Self> {
        Some(Self {
            catalog,
            identity: DependencyIdentity::foreign_data_wrapper(
                catalog.foreign_data_wrapper_id(wrapper.name())?,
            ),
            wrapper,
        })
    }
}

impl ForeignDataWrapperTarget<'_> {
    fn clause(&self, kind: FdwRoutineKind, name: Option<Vec<String>>) -> DescribeFdwRoutine {
        if let Some(parts) = name {
            return DescribeFdwRoutine::named(parts);
        }
        if self
            .wrapper
            .routines()
            .iter()
            .any(|binding| binding.kind() == kind)
        {
            DescribeFdwRoutine::explicit_none()
        } else {
            DescribeFdwRoutine::omitted()
        }
    }
}

impl DescribeTarget for ForeignDataWrapperTarget<'_> {
    type Attributes = DescribeForeignDataWrapperAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let handler = self.wrapper.handler().map(<[String]>::to_vec);
        let validator = self.wrapper.validator().map(|name| {
            let (catalog, schema, local) = name_order(name);
            [catalog, schema, Some(local)]
                .into_iter()
                .flatten()
                .map(str::to_owned)
                .collect()
        });
        let options = self
            .wrapper
            .options()
            .iter()
            .map(|option| {
                DescribeFdwOption::new(option.name().to_owned(), option.value().to_owned())
            })
            .collect();
        Ok(DescribeMetadata::Present(
            DescribeForeignDataWrapperAttributes::new(
                self.clause(FdwRoutineKind::Handler, handler),
                self.clause(FdwRoutineKind::Validator, validator),
                options,
            ),
        ))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Absent)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        related_references(
            self.catalog,
            &self.identity,
            self.catalog
                .direct_dependencies(&self.identity)
                .iter()
                .map(DependencyEdge::target),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        related_references(
            self.catalog,
            &self.identity,
            self.catalog
                .direct_dependents(&self.identity)
                .iter()
                .map(DependencyEdge::dependent),
        )
    }
}

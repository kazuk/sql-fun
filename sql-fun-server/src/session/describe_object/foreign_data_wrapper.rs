//! Project retained foreign data wrapper metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_object::{DescribeTarget, related_references},
        resource_id::name_order,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeFdwOption, DescribeFdwRoutine, DescribeForeignDataWrapperAttributes, DescribeLocation,
    DescribeMetadata, DescribeReference,
};
use ::sql_fun_sqlast::{
    catalog_objects::ForeignDataWrapper,
    context::{
        BaseParseContext, ForeignDataWrapperId,
        dependency::{DependencyEdge, DependencyIdentity},
    },
};

pub(super) struct ForeignDataWrapperTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    wrapper: &'a ForeignDataWrapper,
}

impl<'a> ForeignDataWrapperTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        id: ForeignDataWrapperId,
        wrapper: &'a ForeignDataWrapper,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::foreign_data_wrapper(id),
            wrapper,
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
        let validator = self.wrapper.validator(self.catalog).map(|name| {
            let (catalog, schema, local) = name_order(&name);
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
                handler.map_or_else(DescribeFdwRoutine::absent, DescribeFdwRoutine::named),
                validator.map_or_else(DescribeFdwRoutine::absent, DescribeFdwRoutine::named),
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

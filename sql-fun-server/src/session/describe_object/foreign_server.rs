//! Project retained foreign server metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, related_references},
};
use ::sql_fun_server_api::payloads::{
    DescribeForeignServerAttributes, DescribeLocation, DescribeMetadata, DescribeReference,
};
use ::sql_fun_sqlast::context::{
    BaseParseContext,
    dependency::{DependencyEdge, DependencyIdentity},
};
use ::sql_fun_sqlast::sem::ForeignServerDefinition;

pub(super) struct ForeignServerTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    server: &'a ForeignServerDefinition,
}

impl<'a> ForeignServerTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        server: &'a ForeignServerDefinition,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::ForeignServer(server.name().to_owned()),
            server,
        }
    }
}

impl DescribeTarget for ForeignServerTarget<'_> {
    type Attributes = DescribeForeignServerAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        Ok(DescribeMetadata::Partial(
            DescribeForeignServerAttributes::new(self.server.wrapper().to_owned()),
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

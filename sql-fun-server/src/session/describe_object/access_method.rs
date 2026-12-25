//! Project retained access method metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, related_references},
};

use ::sql_fun_server_api::payloads::{
    DescribeAccessMethodAttributes, DescribeAccessMethodKind, DescribeLocation, DescribeMetadata,
    DescribeReference,
};
use ::sql_fun_sqlast::{
    context::{
        BaseParseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    sem::{AccessMethodDefinition, AccessMethodKind},
};

pub(super) struct AccessMethodTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    method: &'a AccessMethodDefinition,
}

impl<'a> AccessMethodTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        method: &'a AccessMethodDefinition,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::AccessMethod(method.name().to_owned()),
            method,
        }
    }
}

impl DescribeTarget for AccessMethodTarget<'_> {
    type Attributes = DescribeAccessMethodAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let kind = match self.method.kind() {
            AccessMethodKind::Table => DescribeAccessMethodKind::table(),
            AccessMethodKind::Index => DescribeAccessMethodKind::index(),
        };
        Ok(DescribeMetadata::Present(
            DescribeAccessMethodAttributes::new(kind, self.method.handler().to_vec()),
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

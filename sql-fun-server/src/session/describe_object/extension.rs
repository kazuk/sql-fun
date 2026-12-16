//! Project retained extension metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, related_references},
};
use ::sql_fun_server_api::payloads::{
    DescribeExtensionAttributes, DescribeExtensionDeclaration, DescribeLocation, DescribeMetadata,
    DescribeReference,
};
use ::sql_fun_sqlast::context::{
    BaseParseContext, ExtensionDefinition,
    dependency::{DependencyEdge, DependencyIdentity},
};

pub(super) struct ExtensionTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    extension: ExtensionDefinition<'a>,
}

impl<'a> ExtensionTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        name: &str,
        extension: ExtensionDefinition<'a>,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::Extension(name.to_owned()),
            extension,
        }
    }
}

impl DescribeTarget for ExtensionTarget<'_> {
    type Attributes = DescribeExtensionAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let declaration = self.extension.declaration().map(|sql| {
            DescribeExtensionDeclaration::new(sql.schema().map(str::to_owned), sql.if_not_exists())
        });
        Ok(DescribeMetadata::Partial(DescribeExtensionAttributes::new(
            self.extension.schema().map(str::to_owned),
            declaration,
        )))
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

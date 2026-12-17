//! Project retained text search template metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, related_references},
    session::resource_id::name_order,
};

use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeTextSearchTemplateAttributes,
};
use ::sql_fun_sqlast::context::{
    BaseParseContext,
    dependency::{DependencyEdge, DependencyIdentity},
};
use ::sql_fun_sqlast::names::FullName;
use ::sql_fun_sqlast::sem::TextSearchTemplateDefinition;

pub(super) struct TextSearchTemplateTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    template: &'a TextSearchTemplateDefinition,
}

impl<'a> TextSearchTemplateTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        template: &'a TextSearchTemplateDefinition,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::TextSearchTemplate(template.name().clone()),
            template,
        }
    }
}

impl DescribeTarget for TextSearchTemplateTarget<'_> {
    type Attributes = DescribeTextSearchTemplateAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        Ok(DescribeMetadata::Present(
            DescribeTextSearchTemplateAttributes::new(
                self.template.init().map(callback_name),
                callback_name(self.template.lexize()),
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

fn callback_name(name: &FullName) -> Vec<String> {
    let (catalog, schema, local) = name_order(name);
    [catalog, schema, Some(local)]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect()
}

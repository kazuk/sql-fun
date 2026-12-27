//! Project retained text search dictionary metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, qualified_name, related_references},
};

use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeTextSearchDictionaryAttributes,
};
use ::sql_fun_sqlast::{
    catalog_objects::TextSearchDictionary,
    context::{
        BaseParseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
};

pub(super) struct TextSearchDictionaryTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    dictionary: &'a TextSearchDictionary,
}

impl<'a> TextSearchDictionaryTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        dictionary: &'a TextSearchDictionary,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::TextSearchDictionary(dictionary.id()),
            dictionary,
        }
    }
}

impl DescribeTarget for TextSearchDictionaryTarget<'_> {
    type Attributes = DescribeTextSearchDictionaryAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let template = self
            .catalog
            .text_search_template_by_id(self.dictionary.template_id())
            .ok_or_else(|| {
                JsonRpcError::describe_error(-32603, "missing text search template for dictionary")
            })?;
        Ok(DescribeMetadata::Partial(
            DescribeTextSearchDictionaryAttributes::new(qualified_name(template.name())),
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

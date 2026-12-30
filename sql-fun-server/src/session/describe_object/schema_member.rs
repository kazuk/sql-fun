//! Describe schema-owned objects using their registered catalog relationships.

use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_object::{DescribeTarget, assemble, qualified_name, related_references},
        describe_resolution::ResolvedTarget,
        resource_id::{ResourceKey, resource_name},
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeCollationAttributes, DescribeConversionAttributes, DescribeLocation, DescribeMetadata,
    DescribeObjectReference, DescribeObjectResponse, DescribeReference,
    DescribeTextSearchConfigurationAttributes, DescribeTextSearchParserAttributes, ListObjectKind,
};
use ::sql_fun_sqlast::{
    context::{
        BaseParseContext, ConflictInfoRead, FrozenBaseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    names::FullName,
};

macro_rules! member_target {
    ($target:ident, $attributes:ident) => {
        pub(super) struct $target<'a> {
            catalog: &'a dyn BaseParseContext,
            name: &'a FullName,
            identity: DependencyIdentity,
        }

        impl<'a> $target<'a> {
            pub(super) const fn new(
                catalog: &'a dyn BaseParseContext,
                name: &'a FullName,
                identity: DependencyIdentity,
            ) -> Self {
                Self {
                    catalog,
                    name,
                    identity,
                }
            }
        }

        impl DescribeTarget for $target<'_> {
            type Attributes = $attributes;
            type Children = ();

            fn creation(&self) -> DescribeMetadata<DescribeLocation> {
                DescribeMetadata::NotRetained
            }
            fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
                DescribeMetadata::NotRetained
            }
            fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
                Ok(DescribeMetadata::Partial($attributes::new(qualified_name(
                    self.name,
                ))))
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
    };
}

member_target!(CollationTarget, DescribeCollationAttributes);
member_target!(ConversionTarget, DescribeConversionAttributes);
member_target!(ParserTarget, DescribeTextSearchParserAttributes);
member_target!(
    ConfigurationTarget,
    DescribeTextSearchConfigurationAttributes
);

pub(super) const fn supports(key: &ResourceKey) -> bool {
    matches!(
        key,
        ResourceKey::Collation(_)
            | ResourceKey::Conversion(_)
            | ResourceKey::TextSearchParser(_)
            | ResourceKey::TextSearchConfiguration(_)
    )
}

pub(super) fn describe(
    catalog: &FrozenBaseContext,
    wire: &str,
    key: &ResourceKey,
    resolved: ResolvedTarget<'_>,
) -> Option<Result<DescribeObjectResponse, JsonRpcError>> {
    match (key, resolved) {
        (ResourceKey::Collation(name), ResolvedTarget::Collation(_)) => {
            catalog.collation_id(name).map(|id| {
                assemble(
                    wire,
                    &CollationTarget::new(catalog, name, DependencyIdentity::Collation(id)),
                )
            })
        }
        (ResourceKey::Conversion(name), ResolvedTarget::Conversion(value)) => Some(assemble(
            wire,
            &ConversionTarget::new(catalog, name, DependencyIdentity::Conversion(value.id())),
        )),
        (ResourceKey::TextSearchParser(name), ResolvedTarget::TextSearchParser(value)) => {
            Some(assemble(
                wire,
                &ParserTarget::new(
                    catalog,
                    name,
                    DependencyIdentity::TextSearchParser(value.id()),
                ),
            ))
        }
        (
            ResourceKey::TextSearchConfiguration(name),
            ResolvedTarget::TextSearchConfiguration(value),
        ) => Some(assemble(
            wire,
            &ConfigurationTarget::new(
                catalog,
                name,
                DependencyIdentity::TextSearchConfiguration(value.id()),
            ),
        )),
        _ => None,
    }
}

pub(super) fn reference(
    catalog: &dyn BaseParseContext,
    identity: &DependencyIdentity,
) -> Option<DescribeReference> {
    let collation_name;
    let (kind, name) = match identity {
        DependencyIdentity::Collation(id) => {
            collation_name = catalog.collation_by_id(*id)?.qualified_name();
            (ListObjectKind::Collation, &collation_name)
        }
        DependencyIdentity::Conversion(id) => (
            ListObjectKind::Conversion,
            catalog.conversion_by_id(*id)?.name(),
        ),
        DependencyIdentity::TextSearchParser(id) => (
            ListObjectKind::TextSearchParser,
            catalog.text_search_parser_by_id(*id)?.name(),
        ),
        DependencyIdentity::TextSearchConfiguration(id) => (
            ListObjectKind::TextSearchConfiguration,
            catalog.text_search_configuration_binding(*id)?.0,
        ),
        _ => return None,
    };
    Some(DescribeReference::Object(DescribeObjectReference::from(
        format!("{}:{}", kind.resource_token(), resource_name(name)).as_str(),
    )))
}

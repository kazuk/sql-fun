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
    catalog_objects::{Conversion, TextSearchConfiguration, TextSearchParser},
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
            describe_collation(catalog, wire, name)
        }
        (ResourceKey::Conversion(name), ResolvedTarget::Conversion(value)) => {
            Some(describe_conversion(catalog, wire, name, value))
        }
        (ResourceKey::TextSearchParser(name), ResolvedTarget::TextSearchParser(value)) => {
            Some(describe_parser(catalog, wire, name, value))
        }
        (
            ResourceKey::TextSearchConfiguration(name),
            ResolvedTarget::TextSearchConfiguration(value),
        ) => Some(describe_configuration(catalog, wire, name, value)),
        _ => None,
    }
}

fn describe_collation(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
) -> Option<Result<DescribeObjectResponse, JsonRpcError>> {
    catalog.collation_id(name).map(|id| {
        assemble(
            wire,
            &CollationTarget::new(catalog, name, DependencyIdentity::Collation(id)),
        )
    })
}
fn describe_conversion(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &Conversion,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(
        wire,
        &ConversionTarget::new(catalog, name, DependencyIdentity::Conversion(value.id())),
    )
}
fn describe_parser(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &TextSearchParser,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(
        wire,
        &ParserTarget::new(
            catalog,
            name,
            DependencyIdentity::TextSearchParser(value.id()),
        ),
    )
}
fn describe_configuration(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &TextSearchConfiguration,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(
        wire,
        &ConfigurationTarget::new(
            catalog,
            name,
            DependencyIdentity::TextSearchConfiguration(value.id()),
        ),
    )
}

pub(super) fn reference(
    catalog: &dyn BaseParseContext,
    identity: &DependencyIdentity,
) -> Option<DescribeReference> {
    match identity {
        DependencyIdentity::Collation(id) => collation_reference(catalog, *id),
        DependencyIdentity::Conversion(id) => conversion_reference(catalog, *id),
        DependencyIdentity::TextSearchParser(id) => parser_reference(catalog, *id),
        DependencyIdentity::TextSearchConfiguration(id) => configuration_reference(catalog, *id),
        _ => None,
    }
}

fn object_reference(kind: ListObjectKind, name: &FullName) -> DescribeReference {
    DescribeReference::Object(DescribeObjectReference::from(
        format!("{}:{}", kind.resource_token(), resource_name(name)).as_str(),
    ))
}

fn collation_reference(
    catalog: &dyn BaseParseContext,
    id: ::sql_fun_sqlast::catalog_objects::CollationId,
) -> Option<DescribeReference> {
    let name = catalog.collation_by_id(id)?.qualified_name();
    Some(object_reference(ListObjectKind::Collation, &name))
}
fn conversion_reference(
    catalog: &dyn BaseParseContext,
    id: ::sql_fun_sqlast::sem::ConversionId,
) -> Option<DescribeReference> {
    Some(object_reference(
        ListObjectKind::Conversion,
        catalog.conversion_by_id(id)?.name(),
    ))
}
fn parser_reference(
    catalog: &dyn BaseParseContext,
    id: ::sql_fun_sqlast::sem::TextSearchParserId,
) -> Option<DescribeReference> {
    Some(object_reference(
        ListObjectKind::TextSearchParser,
        catalog.text_search_parser_by_id(id)?.name(),
    ))
}
fn configuration_reference(
    catalog: &dyn BaseParseContext,
    id: ::sql_fun_sqlast::sem::TextSearchConfigurationId,
) -> Option<DescribeReference> {
    Some(object_reference(
        ListObjectKind::TextSearchConfiguration,
        catalog.text_search_configuration_binding(id)?.0,
    ))
}

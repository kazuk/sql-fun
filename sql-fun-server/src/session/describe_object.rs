//! Resolve catalog identities and dispatch to kind-specific description providers.

mod table;

use self::table::TableTarget;
use crate::json_rpc::JsonRpcError;
use crate::session::{
    describe_resolution::{ResolvedTarget, resolve},
    facade::Session,
    resource_id::{ResourceKey, resource_name},
};
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{
        DescribeConstraintReference, DescribeDefinition, DescribeInlineForeignKeyReference,
        DescribeLocation, DescribeMetadata, DescribeObjectArgs, DescribeObjectReference,
        DescribeObjectResponse, DescribeReference,
    },
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, GetSourcePathWithSpan, dependency::DependencyIdentity},
    sem::Kind,
};

/// Adapter for one exact resolved catalog object.
pub(super) trait DescribeTarget {
    fn creation(&self) -> DescribeMetadata<DescribeLocation>;
    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>>;
    type Attributes;
    type Children;

    fn attributes(&self) -> DescribeMetadata<Self::Attributes>;
    fn children(&self) -> DescribeMetadata<Self::Children>;
    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>>;
    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>>;
}

impl Session<'_, '_> {
    pub(super) fn describe_object(
        &self,
        args: &DescribeObjectArgs,
    ) -> Result<DescribeObjectResponse, JsonRpcError> {
        let schema = self
            .context(args.context_handle())
            .ok_or(SqlFunServerApiError::InvalidContextHandle)?;
        describe(schema.base_context(), args.resource_id())
    }
}

fn describe(
    catalog: &dyn BaseParseContext,
    wire: &str,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    let key = ResourceKey::parse(wire)
        .ok_or_else(|| JsonRpcError::describe_error(-32602, "invalid resource ID"))?;
    let resolved = resolve(catalog, &key)?;
    match (&key, resolved) {
        (ResourceKey::Table(name), ResolvedTarget::Table(table)) => Ok(assemble(
            wire,
            &TableTarget {
                catalog,
                name,
                table,
            },
        )),
        _ => Err(JsonRpcError::describe_error(
            -32031,
            "description unavailable for resource kind",
        )),
    }
}

fn assemble<T: DescribeTarget>(wire: &str, adapter: &T) -> DescribeObjectResponse
where
    DescribeDefinition: From<(
        DescribeMetadata<T::Attributes>,
        DescribeMetadata<T::Children>,
    )>,
{
    DescribeObjectResponse::new(
        wire,
        adapter.creation(),
        adapter.alterations(),
        DescribeDefinition::from((adapter.attributes(), adapter.children())),
        adapter.dependencies(),
        adapter.dependents(),
    )
}

fn location(statement: &impl GetSourcePathWithSpan) -> Option<DescribeLocation> {
    let path = statement.get_source_path().to_str()?;
    let span = statement.get_span();
    (!path.is_empty() && !span.is_empty())
        .then(|| DescribeLocation::new(path, span.offset(), span.offset() + span.len()))
}

fn retained_subset<T>(values: Vec<T>) -> DescribeMetadata<Vec<T>> {
    if values.is_empty() {
        DescribeMetadata::NotRetained
    } else {
        DescribeMetadata::Partial(values)
    }
}

fn reference(
    catalog: &dyn BaseParseContext,
    identity: &DependencyIdentity,
) -> Option<DescribeReference> {
    let (kind, name) = match identity {
        DependencyIdentity::Constraint(owner, name) => {
            return Some(DescribeReference::Constraint(
                DescribeConstraintReference::new(&format!("table:{}", resource_name(owner)), name),
            ));
        }
        DependencyIdentity::InlineForeignKey(owner, slot) => {
            return Some(DescribeReference::InlineForeignKey(
                DescribeInlineForeignKeyReference::new(
                    &format!("table:{}", resource_name(owner)),
                    *slot,
                ),
            ));
        }
        DependencyIdentity::Index(name) => ("index", name),
        DependencyIdentity::Relation(name) | DependencyIdentity::ViewDefault(name) => {
            let kind = match catalog.object_kind(name)? {
                Kind::Table => "table",
                Kind::View => "view",
                Kind::MaterializedView => "materialized-view",
                Kind::Sequence => "sequence",
                Kind::Index => "index",
                Kind::CompositeType => "type",
            };
            (kind, name)
        }
    };
    Some(DescribeReference::Object(DescribeObjectReference::from(
        format!("{kind}:{}", resource_name(name)).as_str(),
    )))
}

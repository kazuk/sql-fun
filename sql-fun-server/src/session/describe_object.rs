//! Resolve catalog identities and dispatch to kind-specific description providers.

use crate::json_rpc::JsonRpcError;
use crate::session::{
    facade::Session,
    resource_id::{ResourceId, ResourceKey, operator_id, resource_type, routine_id},
};
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{
        DescribeDefinition, DescribeLocation, DescribeMetadata, DescribeObjectArgs,
        DescribeObjectResponse, DescribeReference, ListObjectKind as Kind,
    },
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, CastCatalogLayer},
    names::{FullName, OperatorName},
    sem::{Kind as RelationKind, OperatorFamilyKey, RuleIdentity, TriggerIdentity},
};

/// Adapter for one exact resolved catalog object.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "concrete adapters land in follow-up issues")
)]
pub(super) trait DescribeTarget {
    type Attributes;
    type Children;
    type Definition;

    fn creation(&self) -> DescribeMetadata<DescribeLocation>;
    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>>;
    fn attributes(&self) -> DescribeMetadata<Self::Attributes>;
    fn children(&self) -> DescribeMetadata<Self::Children>;
    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>>;
    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>>;
    fn definition(
        attributes: DescribeMetadata<Self::Attributes>,
        children: DescribeMetadata<Self::Children>,
    ) -> Self::Definition;

    fn describe(&self, resource_id: &str) -> DescribeObjectResponse<Self::Definition> {
        DescribeObjectResponse {
            resource_id: resource_id.to_owned(),
            creation: self.creation(),
            alterations: self.alterations(),
            definition: Self::definition(self.attributes(), self.children()),
            dependencies: self.dependencies(),
            dependents: self.dependents(),
        }
    }
}

impl Session<'_, '_> {
    pub(super) fn describe_object(
        &self,
        args: &DescribeObjectArgs,
    ) -> Result<DescribeObjectResponse, JsonRpcError> {
        let schema = self
            .context(&args.context_handle)
            .ok_or(SqlFunServerApiError::InvalidContextHandle)?;
        describe(schema.base_context(), &args.resource_id, pending_adapter)
    }
}

fn pending_adapter(
    _: &dyn BaseParseContext,
    _: &ResourceId<'_>,
) -> Option<DescribeObjectResponse<DescribeDefinition>> {
    None
}

fn describe<D>(
    catalog: &dyn BaseParseContext,
    wire: &str,
    dispatch: impl FnOnce(&dyn BaseParseContext, &ResourceId<'_>) -> Option<DescribeObjectResponse<D>>,
) -> Result<DescribeObjectResponse<D>, JsonRpcError> {
    let id = ResourceId::parse(wire)
        .ok_or_else(|| JsonRpcError::describe_error(-32602, "invalid resource ID"))?;
    match count_matches(catalog, &id) {
        0 => Err(JsonRpcError::describe_error(-32054, "resource not found")),
        1 => dispatch(catalog, &id).ok_or_else(|| {
            JsonRpcError::describe_error(-32031, "description unavailable for resource kind")
        }),
        _ => Err(JsonRpcError::describe_error(
            -32011,
            "ambiguous resource identity",
        )),
    }
}

#[cfg(test)]
mod tests {
    use crate::schema_cache::test_helpers::SchemaProject;
    use crate::session::describe_object::{DescribeTarget, describe};
    use ::sql_fun_server_api::payloads::{
        DescribeConstraintReference, DescribeLocation, DescribeMetadata, DescribeObjectReference,
        DescribeReference,
    };

    #[derive(::serde::Serialize)]
    struct TableDefinition {
        attributes: DescribeMetadata<bool>,
        children: DescribeMetadata<Vec<String>>,
    }

    struct Table;

    impl DescribeTarget for Table {
        type Attributes = bool;
        type Children = Vec<String>;
        type Definition = TableDefinition;

        fn creation(&self) -> DescribeMetadata<DescribeLocation> {
            DescribeMetadata::Present(DescribeLocation {
                path: "registry.sql".to_owned(),
                start: 0,
                end: 44,
            })
        }

        fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
            DescribeMetadata::Present(vec![])
        }

        fn attributes(&self) -> DescribeMetadata<Self::Attributes> {
            DescribeMetadata::Present(true)
        }

        fn children(&self) -> DescribeMetadata<Self::Children> {
            DescribeMetadata::NotRetained
        }

        fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
            DescribeMetadata::Partial(vec![DescribeReference::Object(DescribeObjectReference {
                resource_id: "type:pg_catalog.int4".to_owned(),
            })])
        }

        fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
            DescribeMetadata::Present(vec![DescribeReference::Constraint(
                DescribeConstraintReference {
                    owner_resource_id: "table:public.other".to_owned(),
                    name: "fk".to_owned(),
                },
            )])
        }

        fn definition(
            attributes: DescribeMetadata<Self::Attributes>,
            children: DescribeMetadata<Self::Children>,
        ) -> Self::Definition {
            TableDefinition {
                attributes,
                children,
            }
        }
    }

    #[tokio::test]
    async fn resolved_target_yields_all_typed_metadata_categories() {
        let project = SchemaProject::new();
        let schema = project.initialized_schema(&project.service()).await;
        let result = describe(schema.base_context(), "table:public.retained", |_, id| {
            Some(Table.describe(id.wire))
        });
        let reply = result.map_or_else(
            |error| ::serde_json::to_value(error).unwrap(),
            |response| ::serde_json::to_value(response).unwrap(),
        );
        assert_eq!(
            reply,
            ::serde_json::json!({
                "resource_id": "table:public.retained",
                "creation": {"status": "present", "value": {"path": "registry.sql", "start": 0, "end": 44}},
                "alterations": {"status": "present", "value": []},
                "definition": {
                    "attributes": {"status": "present", "value": true},
                    "children": {"status": "not_retained"}
                },
                "dependencies": {"status": "partial", "value": [
                    {"kind": "object", "resource_id": "type:pg_catalog.int4"}
                ]},
                "dependents": {"status": "present", "value": [
                    {"kind": "constraint", "owner_resource_id": "table:public.other", "name": "fk"}
                ]}
            })
        );
    }
}

fn count_matches(catalog: &dyn BaseParseContext, id: &ResourceId<'_>) -> usize {
    match &id.key {
        ResourceKey::Named(name) => usize::from(contains_named(catalog, id.kind, name)),
        ResourceKey::Routine(name) => catalog
            .routine_definitions(name)
            .iter()
            .filter(|definition| {
                if definition.is_procedure() {
                    id.kind == Kind::Procedure
                } else if definition.is_aggregate() {
                    id.kind == Kind::Aggregate
                } else {
                    id.kind == Kind::Function
                }
            })
            .flat_map(|definition| definition.overloads().iter())
            .filter(|overload| {
                routine_id(
                    id.kind,
                    name,
                    overload.params(),
                    overload.ret_type().as_ref(),
                ) == id.wire
            })
            .count(),
        ResourceKey::Operator(name, left, right) => {
            operator_matches(catalog, id.wire, name, *left, *right)
        }
        ResourceKey::Cast(source, target) => usize::from(contains_cast(catalog, source, target)),
        ResourceKey::Rule(parent, name) => {
            usize::from(catalog.rule(&RuleIdentity::new(parent, name)).is_some())
        }
        ResourceKey::Trigger(parent, name) => {
            let identity = match parent {
                Some(parent) => TriggerIdentity::postgres(parent, name),
                None => TriggerIdentity::sqlite(name),
            };
            usize::from(identity.name() == name && catalog.trigger(&identity).is_some())
        }
        ResourceKey::AccessMethodMember(name, method) => {
            if id.kind == Kind::OperatorFamily {
                usize::from(
                    catalog
                        .operator_family(&OperatorFamilyKey::new(name.clone(), method))
                        .is_some(),
                )
            } else {
                usize::from(
                    catalog
                        .operator_class_definition(name, method)
                        .is_some_and(|class| class.qualified_name() == *name),
                )
            }
        }
    }
}

fn contains_named(catalog: &dyn BaseParseContext, kind: Kind, name: &FullName) -> bool {
    let local = name.name().as_str();
    let global = name.schema().is_none();
    match kind {
        Kind::Schema => global && catalog.schema_definition(local).is_some(),
        Kind::Extension => global && catalog.extension_exists(local),
        Kind::ForeignDataWrapper => global && catalog.foreign_data_wrapper(local).is_some(),
        Kind::ForeignServer => global && catalog.foreign_server(local).is_some(),
        Kind::AccessMethod => global && catalog.access_method(local).is_some(),
        Kind::TextSearchTemplate => catalog.text_search_template(name).is_some(),
        Kind::TextSearchDictionary => catalog.text_search_dictionary(name).is_some(),
        Kind::Type => catalog.get_type_impl(name).is_some(),
        Kind::Table => contains_relation(catalog, name, RelationKind::Table),
        Kind::View => contains_relation(catalog, name, RelationKind::View),
        Kind::MaterializedView => contains_relation(catalog, name, RelationKind::MaterializedView),
        Kind::Sequence => contains_relation(catalog, name, RelationKind::Sequence),
        Kind::Index => contains_relation(catalog, name, RelationKind::Index),
        _ => false,
    }
}

fn contains_relation(catalog: &dyn BaseParseContext, name: &FullName, kind: RelationKind) -> bool {
    use ::sql_fun_sqlast::ast::Dialect;
    let canonical =
        Dialect::from(catalog.metadata()) != Dialect::sqlite() || name.sqlite_identity() == *name;
    canonical && catalog.object_kind(name) == Some(kind)
}

fn operator_matches(
    catalog: &dyn BaseParseContext,
    wire: &str,
    name: &FullName,
    left: bool,
    right: bool,
) -> usize {
    if name.catalog().is_some() {
        return 0;
    }
    let operator = OperatorName::from_full_name(name);
    let Some(definition) = catalog.get_operator_op(&operator, left, right) else {
        return 0;
    };
    let mut count = 0;
    definition.visit_operands(|left, right| {
        let left = resource_type(left);
        let right = resource_type(right);
        if operator_id(name, &left, &right) == wire {
            count += 1;
        }
    });
    count
}

fn contains_cast(catalog: &dyn BaseParseContext, source_key: &str, target_key: &str) -> bool {
    let mut layer = catalog;
    loop {
        if layer.local_cast_sources().iter().any(|source| {
            resource_type(Some(source)) == source_key
                && layer.local_cast_targets(source).iter().any(|target| {
                    resource_type(Some(target)) == target_key
                        && catalog.has_declared_cast(source, target)
                })
        }) {
            return true;
        }
        match layer.cast_catalog_layer() {
            CastCatalogLayer::Builtin => return false,
            CastCatalogLayer::Schema(parent) => layer = parent,
        }
    }
}

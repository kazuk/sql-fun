//! Resolve catalog identities and dispatch to kind-specific description providers.

use crate::json_rpc::JsonRpcError;
use crate::session::{
    describe_resolution::{ResolvedTarget, resolve},
    facade::Session,
    resource_id::ResourceKey,
};
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{
        DescribeDefinition, DescribeLocation, DescribeMetadata, DescribeObjectArgs,
        DescribeObjectResponse, DescribeReference, NoDescription,
    },
};
use ::sql_fun_sqlast::context::BaseParseContext;

/// Adapter for one exact resolved catalog object.
pub(super) trait DescribeTarget {
    type Attributes;
    type Children;

    fn creation(&self) -> DescribeMetadata<DescribeLocation>;
    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>>;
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
        describe(schema.base_context(), args.resource_id(), pending_adapter)
    }
}

type Adapter<'a, A, C> = Box<dyn DescribeTarget<Attributes = A, Children = C> + 'a>;

fn pending_adapter<'a>(
    _: &'a dyn BaseParseContext,
    _: &'a ResolvedTarget<'a>,
) -> Option<Adapter<'a, NoDescription, NoDescription>> {
    None
}

fn describe<A, C>(
    catalog: &dyn BaseParseContext,
    wire: &str,
    dispatch: impl for<'a> FnOnce(
        &'a dyn BaseParseContext,
        &'a ResolvedTarget<'a>,
    ) -> Option<Adapter<'a, A, C>>,
) -> Result<DescribeObjectResponse<A, C>, JsonRpcError> {
    let key = ResourceKey::parse(wire)
        .ok_or_else(|| JsonRpcError::describe_error(-32602, "invalid resource ID"))?;
    let resolved = resolve(catalog, &key)?;
    let kind = resolved.kind();
    let adapter = dispatch(catalog, &resolved).ok_or_else(|| {
        JsonRpcError::describe_error(-32031, "description unavailable for resource kind")
    })?;
    Ok(DescribeObjectResponse::new(
        wire,
        adapter.creation(),
        adapter.alterations(),
        DescribeDefinition::new(kind, adapter.attributes(), adapter.children()),
        adapter.dependencies(),
        adapter.dependents(),
    ))
}

#[cfg(test)]
mod tests {
    use crate::schema_cache::test_helpers::SchemaProject;
    use crate::session::{
        describe_object::{Adapter, DescribeTarget, describe},
        describe_resolution::ResolvedTarget,
    };
    use ::sql_fun_server_api::payloads::{
        DescribeConstraintReference, DescribeLocation, DescribeMetadata, DescribeObjectReference,
        DescribeReference,
    };
    use ::sql_fun_sqlast::sem::CreateTable;

    struct Table<'a>(&'a CreateTable);

    impl DescribeTarget for Table<'_> {
        type Attributes = bool;
        type Children = Vec<String>;

        fn creation(&self) -> DescribeMetadata<DescribeLocation> {
            DescribeMetadata::Present(DescribeLocation::new("registry.sql", 0, 44))
        }

        fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
            DescribeMetadata::Present(vec![])
        }

        fn attributes(&self) -> DescribeMetadata<Self::Attributes> {
            DescribeMetadata::Present(self.0.name().full_name().name().as_str() == "retained")
        }

        fn children(&self) -> DescribeMetadata<Self::Children> {
            DescribeMetadata::NotRetained
        }

        fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
            DescribeMetadata::Partial(vec![DescribeReference::Object(
                DescribeObjectReference::from("type:pg_catalog.int4"),
            )])
        }

        fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
            DescribeMetadata::Present(vec![DescribeReference::Constraint(
                DescribeConstraintReference::new("table:public.other", "fk"),
            )])
        }
    }

    #[tokio::test]
    async fn resolved_target_yields_all_typed_metadata_categories() {
        fn dispatch<'a>(
            _: &'a dyn ::sql_fun_sqlast::context::BaseParseContext,
            resolved: &'a ResolvedTarget<'a>,
        ) -> Option<Adapter<'a, bool, Vec<String>>> {
            let ResolvedTarget::Table(table) = resolved else {
                return None;
            };
            Some(Box::new(Table(table)))
        }

        let project = SchemaProject::new();
        let schema = project.initialized_schema(&project.service()).await;
        let result = describe(schema.base_context(), "table:public.retained", dispatch);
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
                    "kind": "Table",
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
    #[tokio::test]
    async fn resolved_resource_without_selected_adapter_returns_explicit_error() {
        let project = SchemaProject::new();
        let schema = project.initialized_schema(&project.service()).await;
        let result = describe::<bool, Vec<String>>(
            schema.base_context(),
            "table:public.retained",
            |_, resolved| {
                assert!(matches!(resolved, ResolvedTarget::Table(_)));
                None
            },
        );
        let Err(error) = result else {
            panic!("expected unavailable adapter error");
        };
        assert_eq!(::serde_json::to_value(error).unwrap()["code"], -32031);
    }
}

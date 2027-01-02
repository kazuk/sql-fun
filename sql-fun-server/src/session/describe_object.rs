//! Resolve catalog identities and dispatch to kind-specific description providers.

mod access_method;
mod cast;
mod extension;
mod foreign_data_wrapper;
mod foreign_server;
mod function;
mod index;
mod operator;
mod operator_class;
mod operator_family;
mod operator_family_member;
mod privilege;
mod rule;
mod schema;
mod schema_member;
mod sequence;
mod table;
mod tablespace;
mod text_search_dictionary;
mod text_search_template;
mod trigger;
mod type_definition;
mod view;

pub(super) use self::tablespace::TablespaceTarget;

use self::{
    access_method::AccessMethodTarget, text_search_dictionary::TextSearchDictionaryTarget,
    text_search_template::TextSearchTemplateTarget,
};

use self::{
    extension::ExtensionTarget, foreign_data_wrapper::ForeignDataWrapperTarget,
    foreign_server::ForeignServerTarget, index::IndexTarget, sequence::SequenceTarget,
    table::TableTarget, type_definition::TypeTarget, view::ViewTarget,
};
use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_resolution::{self, ResolvedTarget, resolve},
        facade::Session,
        resource_id::{
            ResourceKey, RoutineKind, cast_id, name_order, named_resource_id, operator_id,
            resource_name, resource_type, routine_id,
        },
    },
};
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{
        DescribeColumnReference, DescribeConstraintReference, DescribeDefinition,
        DescribeInlineForeignKeyReference, DescribeLocation, DescribeMetadata, DescribeObjectArgs,
        DescribeObjectReference, DescribeObjectResponse, DescribeReference, DescribeTypeReference,
        ListObjectKind,
    },
};
use ::sql_fun_sqlast::{
    catalog_objects::{
        AccessMethod, Cast, ForeignDataWrapper, ForeignTable, Index, OperatorClass, OperatorFamily,
        Rule, Schema, Sequence, Table, Tablespace, TextSearchDictionary, TextSearchTemplate,
        Trigger, Type, View,
    },
    context::{
        BaseParseContext, ExtensionDefinition, ForeignDataWrapperId, ForeignServerBinding,
        FrozenBaseContext, GetSourcePathWithSpan, SchemaFileContext,
        dependency::{CastIdentity, DependencyIdentity},
    },
    names::{ColumnName, FullName},
    sem::{
        Kind, OperatorIdentity, OwnershipIdentity, SourcePathWithSpan, TableId, TypeReference,
        ViewId, WithTypmod,
    },
};

use std::{collections::HashSet, path::Path};

/// Adapter for one exact resolved catalog object.
pub(super) trait DescribeTarget {
    fn creation(&self) -> DescribeMetadata<DescribeLocation>;
    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>>;
    type Attributes;
    type Children;

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError>;
    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError>;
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

fn table_context(base: &FrozenBaseContext, table: &Table) -> SchemaFileContext {
    SchemaFileContext::new(
        table.get_source_path_with_span().source_path(),
        base,
        base.get_args(),
        base.catalog().metadata(),
    )
}

fn type_context(base: &FrozenBaseContext, name: &FullName) -> SchemaFileContext {
    // Builtins have no originating SQL file.
    let path = base
        .catalog()
        .type_creation_location(name)
        .map_or_else(|| Path::new(""), SourcePathWithSpan::source_path);
    SchemaFileContext::new(path, base, base.get_args(), base.catalog().metadata())
}

fn describe(
    catalog: &FrozenBaseContext,
    wire: &str,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    describe_with(catalog, wire, |key, resolved| {
        if schema_member::supports(key) {
            return schema_member::describe(catalog, wire, key, resolved);
        }
        if matches!(key, ResourceKey::Rule(..) | ResourceKey::Trigger(..)) {
            return describe_attachment(catalog, wire, key, resolved);
        }
        if let ResolvedTarget::Routine(kind, name, routine) = resolved {
            return Some(describe_routine(catalog, wire, kind, name, &routine));
        }
        match (key, resolved) {
            (ResourceKey::Schema(name), ResolvedTarget::Schema(value)) => {
                Some(describe_schema(catalog, wire, name, value))
            }
            (ResourceKey::Cast(..), ResolvedTarget::Cast(source, target, value)) => {
                Some(describe_cast(catalog, wire, source, target, value))
            }
            (ResourceKey::Table(name), ResolvedTarget::ForeignTable(value)) => {
                Some(describe_foreign_table(catalog, wire, name, value))
            }
            (ResourceKey::Table(name), ResolvedTarget::Table(value)) => {
                Some(describe_table(catalog, wire, name, value))
            }
            (ResourceKey::MaterializedView(_), ResolvedTarget::MaterializedView(value)) => {
                describe_materialized_view(catalog, wire, value)
            }
            (ResourceKey::View(name), ResolvedTarget::View(value)) => {
                describe_view(catalog, wire, name, value)
            }
            (ResourceKey::Index(_), ResolvedTarget::Index(value)) => {
                Some(describe_index(catalog, wire, value))
            }
            (ResourceKey::OperatorFamily(..), ResolvedTarget::OperatorFamily(value)) => {
                Some(describe_operator_family(catalog, wire, value))
            }
            (ResourceKey::OperatorClass(..), ResolvedTarget::OperatorClass(value)) => {
                Some(describe_operator_class(catalog, wire, value))
            }
            (ResourceKey::Operator(..), operator) => describe_operator(catalog, wire, &operator),
            (ResourceKey::TextSearchDictionary(_), ResolvedTarget::TextSearchDictionary(value)) => {
                Some(describe_dictionary(catalog, wire, value))
            }
            (ResourceKey::TextSearchTemplate(_), ResolvedTarget::TextSearchTemplate(value)) => {
                Some(describe_template(catalog, wire, value))
            }
            (_, ResolvedTarget::Tablespace(value)) => {
                Some(describe_tablespace(catalog, wire, value))
            }
            (ResourceKey::AccessMethod(_), ResolvedTarget::AccessMethod(value)) => {
                Some(describe_access_method(catalog, wire, value))
            }
            (ResourceKey::ForeignDataWrapper(_), ResolvedTarget::ForeignDataWrapper(id, value)) => {
                Some(describe_wrapper(catalog, wire, id, value))
            }
            (ResourceKey::ForeignServer(_), ResolvedTarget::ForeignServer(value)) => {
                Some(describe_server(catalog, wire, value))
            }
            (ResourceKey::Extension(_), ResolvedTarget::Extension(value)) => {
                Some(describe_extension(catalog, wire, value))
            }
            (ResourceKey::Sequence(_), ResolvedTarget::Sequence(value)) => {
                Some(describe_sequence(catalog, wire, value))
            }
            (ResourceKey::Type(name), ResolvedTarget::Type(value)) => {
                Some(describe_type(catalog, wire, name, value))
            }
            _ => None,
        }
    })
}

fn describe_attachment(
    catalog: &FrozenBaseContext,
    wire: &str,
    key: &ResourceKey,
    resolved: ResolvedTarget<'_>,
) -> Option<Result<DescribeObjectResponse, JsonRpcError>> {
    match (key, resolved) {
        (ResourceKey::Trigger(..), ResolvedTarget::Trigger(value)) => {
            Some(describe_trigger(catalog, wire, value))
        }
        (ResourceKey::Rule(parent, _), ResolvedTarget::Rule(value)) => {
            Some(describe_rule(catalog, wire, parent, value))
        }
        _ => None,
    }
}

fn describe_routine(
    catalog: &FrozenBaseContext,
    wire: &str,
    kind: RoutineKind,
    name: &FullName,
    routine: &describe_resolution::ResolvedRoutine,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    match kind {
        RoutineKind::Procedure => describe_procedure(catalog, wire, name, routine),
        RoutineKind::Function => describe_function(catalog, wire, name, routine),
        RoutineKind::Aggregate => describe_aggregate(catalog, wire, name, routine),
    }
}

fn describe_schema(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &Schema,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &schema::SchemaTarget::new(catalog, name, value))
}
fn describe_cast(
    catalog: &FrozenBaseContext,
    wire: &str,
    source: TypeReference,
    target: TypeReference,
    value: &Cast,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &cast::CastTarget::new(catalog, source, target, value))
}
fn describe_foreign_table(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &ForeignTable,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    let context = SchemaFileContext::new(
        Path::new(""),
        catalog,
        catalog.get_args(),
        catalog.catalog().metadata(),
    );
    assemble(wire, &table::ForeignTableTarget::new(&context, name, value))
}
fn describe_table(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &Table,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    let context = table_context(catalog, value);
    assemble(wire, &TableTarget::new(&context, name, value))
}
fn describe_materialized_view(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &View,
) -> Option<Result<DescribeObjectResponse, JsonRpcError>> {
    view::MaterializedViewTarget::new(catalog, value).map(|target| assemble(wire, &target))
}
fn describe_view(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &View,
) -> Option<Result<DescribeObjectResponse, JsonRpcError>> {
    let path = value
        .creation_location()
        .map_or_else(|| Path::new(""), SourcePathWithSpan::source_path);
    let context = SchemaFileContext::new(
        path,
        catalog,
        catalog.get_args(),
        catalog.catalog().metadata(),
    );
    ViewTarget::new(&context, name, value).map(|target| assemble(wire, &target))
}
fn describe_index(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &Index,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &IndexTarget::new(catalog, value))
}
fn describe_operator_family(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &OperatorFamily,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(
        wire,
        &operator_family::OperatorFamilyTarget::new(catalog, value),
    )
}
fn describe_operator_class(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &OperatorClass,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(
        wire,
        &operator_class::OperatorClassTarget::new(catalog, value),
    )
}
fn describe_operator(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &ResolvedTarget<'_>,
) -> Option<Result<DescribeObjectResponse, JsonRpcError>> {
    operator::OperatorTarget::from_resolved(catalog, value).map(|target| assemble(wire, &target))
}
fn describe_dictionary(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &TextSearchDictionary,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &TextSearchDictionaryTarget::new(catalog, value))
}
fn describe_template(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &TextSearchTemplate,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &TextSearchTemplateTarget::new(catalog, value))
}
fn describe_tablespace(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &Tablespace,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    TablespaceTarget::describe(catalog, wire, value)
}
fn describe_access_method(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &AccessMethod,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &AccessMethodTarget::new(catalog, value))
}
fn describe_wrapper(
    catalog: &FrozenBaseContext,
    wire: &str,
    id: ForeignDataWrapperId,
    value: &ForeignDataWrapper,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &ForeignDataWrapperTarget::new(catalog, id, value))
}
fn describe_server(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &ForeignServerBinding,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &ForeignServerTarget::new(catalog, value))
}
fn describe_extension(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: ExtensionDefinition<'_>,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &ExtensionTarget::new(catalog, value))
}
fn describe_sequence(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &Sequence,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &SequenceTarget::new(catalog, value))
}
fn describe_type(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    value: &Type,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    let context = type_context(catalog, name);
    assemble(wire, &TypeTarget::new(&context, name, value))
}
fn describe_trigger(
    catalog: &FrozenBaseContext,
    wire: &str,
    value: &Trigger,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &trigger::TriggerTarget::new(catalog, value))
}
fn describe_rule(
    catalog: &FrozenBaseContext,
    wire: &str,
    parent: &FullName,
    value: &Rule,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &rule::RuleTarget::new(catalog, parent, value))
}
fn describe_procedure(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    routine: &describe_resolution::ResolvedRoutine,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(
        wire,
        &function::ProcedureTarget::new(catalog, name, routine),
    )
}
fn describe_function(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    routine: &describe_resolution::ResolvedRoutine,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(wire, &function::FunctionTarget::new(catalog, name, routine))
}
fn describe_aggregate(
    catalog: &FrozenBaseContext,
    wire: &str,
    name: &FullName,
    routine: &describe_resolution::ResolvedRoutine,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    assemble(
        wire,
        &function::AggregateTarget::new(catalog, name, routine),
    )
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod test_sqlite_description {
    use crate::{
        schema_cache::SchemaProject,
        session::{describe_object::describe, resource_id::named_resource_id},
        test_helpers::sqlite_schema,
    };
    use ::sql_fun_sqlast::{context::NamedCatalogKind, sem::Kind};

    #[test]
    fn describe_operator_keeps_inherited_postfix_operands_on_the_left() {
        let project = SchemaProject::new();
        std::fs::write(
            project.home().join("postgres/17/left_unary_op.json"),
            r##"{"#":[{"input":"int4","result":"int4","strict":true}]}"##,
        )
        .unwrap();
        let schema = sqlite_schema(&project, "CREATE TABLE main.items (id INTEGER);");
        let catalog = schema.base_context();
        let Ok(response) = describe(catalog, "operator:pg_catalog.%23:pg_catalog.int4:!") else {
            panic!("expected inherited postfix operator")
        };
        let reply = ::serde_json::to_value(response).unwrap();
        let attrs = &reply["definition"]["attributes"]["value"];
        assert!(attrs["left"].is_object());
        assert!(attrs["right"].is_null());
        assert!(attrs["settings"].is_null());
        assert_eq!(reply["dependencies"]["status"], "not_retained");
        assert!(describe(catalog, "operator:pg_catalog.%23:!:pg_catalog.int4").is_err());
    }

    #[test]
    fn describe_trigger_in_sqlite_schema() {
        let project = SchemaProject::new();
        let schema = sqlite_schema(
            &project,
            r#"
            CREATE TABLE main.items (id INTEGER);
            CREATE TABLE main.sink (id INTEGER);
            CREATE TRIGGER main."Audit:ID" AFTER UPDATE OF missing, id ON items
            BEGIN SELECT NEW.id; INSERT INTO sink VALUES (NEW.id); END;
        "#,
        );
        let catalog = schema.base_context();
        let mut id = None;
        catalog.catalog().local_named_objects(&mut |kind, name| {
            if matches!(kind, NamedCatalogKind::Trigger(_)) {
                id = Some(named_resource_id(kind, "trigger", name));
            }
        });
        let id = id.unwrap();
        assert_eq!(id, "trigger:!:main.audit%3Aid");
        let Ok(response) = describe(catalog, &id) else {
            panic!("missing {id}")
        };
        let reply = ::serde_json::to_value(response).unwrap();
        let attrs = &reply["definition"]["attributes"]["value"];
        assert_eq!(attrs["target"][1], "items");
        assert!(attrs["activation"].is_null());
        let children = &reply["definition"]["children"]["value"];
        assert_eq!(
            children["commands"],
            ::serde_json::json!(["select", "insert"])
        );
        let columns = &children["events"][0]["columns"];
        assert_eq!(columns[0]["resolved"], false);
        assert_eq!(columns[1]["resolved"], true);
        let dependencies = &reply["dependencies"];
        assert_eq!(dependencies["status"], "partial");
        assert!(
            dependencies["value"]
                .as_array()
                .unwrap()
                .iter()
                .any(|reference| reference["resource_id"] == "table:main.sink")
        );
    }

    #[test]
    fn sqlite_catalog_excludes_postgres_global_objects() {
        let project = SchemaProject::new();
        let catalog = sqlite_schema(&project, "CREATE TABLE main.items (id INTEGER);");
        catalog
            .base_context()
            .catalog()
            .local_named_objects(&mut |kind, _| {
                assert!(!matches!(
                    kind,
                    NamedCatalogKind::OperatorClass(_)
                        | NamedCatalogKind::OperatorFamily(_)
                        | NamedCatalogKind::Schema
                        | NamedCatalogKind::Rule(_)
                        | NamedCatalogKind::AccessMethod
                        | NamedCatalogKind::ForeignDataWrapper
                        | NamedCatalogKind::ForeignServer
                ));
            });
        catalog
            .base_context()
            .visit_local_text_search_dictionaries(&mut |_| {
                panic!("unexpected dictionary in SQLite inventory");
            });
        let Err(error) = describe(
            catalog.base_context(),
            "text-search-dictionary:public.words",
        ) else {
            panic!("unexpected dictionary in SQLite");
        };
        assert_eq!(::serde_json::to_value(error).unwrap()["code"], -32054);
        assert!(
            describe(
                catalog.base_context(),
                "operator-class:pg_catalog.int4_ops:btree"
            )
            .is_err()
        );
        assert!(
            describe(
                catalog.base_context(),
                "operator-family:pg_catalog.integer_ops:btree"
            )
            .is_err()
        );
        assert!(describe(catalog.base_context(), "text-search-template:public.plain").is_err());
        assert!(
            describe(
                catalog.base_context(),
                "cast:pg_catalog.int4:pg_catalog.text"
            )
            .is_err()
        );
        assert!(describe(catalog.base_context(), "rule:main.items:plain").is_err());
        assert!(describe(catalog.base_context(), "access-method:plain").is_err());
        assert!(describe(catalog.base_context(), "foreign-server:plain").is_err());
        assert!(describe(catalog.base_context(), "extension:plain").is_err());
        assert!(describe(catalog.base_context(), "foreign-data-wrapper:plain").is_err());
    }

    #[test]
    fn describes_an_inherited_function_in_a_sqlite_context() {
        // #1448 tracks SQLite initialization through the public RPC.
        let project = SchemaProject::new();
        std::fs::write(project.home().join("postgres/17/functions.json"), r#"[{
            "name":"abs","overloads":[{"name":"abs","args":["int4"],"ret":"int4","is_strict":true,"kind":"f","returns_set":false}]
        }]"#).unwrap();
        let catalog = sqlite_schema(&project, "CREATE TABLE main.items (id INTEGER);");
        assert!(
            describe(
                catalog.base_context(),
                "proc:pg_catalog.abs:1:I!pg_catalog.int4:!"
            )
            .is_err()
        );
        let id = "func:pg_catalog.abs:1:I!pg_catalog.int4:pg_catalog.int4";
        let Ok(response) = describe(catalog.base_context(), id) else {
            panic!("expected an inherited function");
        };
        let response = ::serde_json::to_value(response).unwrap();
        assert_eq!(response["resource_id"], id);
        assert_eq!(response["creation"]["status"], "not_retained");
        assert_eq!(response["definition"]["children"]["value"][0]["mode"], "In");
    }

    #[test]
    fn describes_an_inherited_aggregate_in_a_sqlite_context() {
        let project = SchemaProject::new();
        std::fs::write(project.home().join("postgres/17/functions.json"), r#"[{
            "name":"total","overloads":[{"name":"total","args":["int4"],"ret":"int4","is_strict":false,"kind":"a","returns_set":false}]
        }]"#).unwrap();
        let catalog = sqlite_schema(&project, "CREATE TABLE main.items (id INTEGER);");
        let id = "aggregate:pg_catalog.total:1:I!pg_catalog.int4:pg_catalog.int4";
        let Ok(response) = describe(catalog.base_context(), id) else {
            panic!("expected an inherited aggregate");
        };
        let response = ::serde_json::to_value(response).unwrap();
        assert_eq!(response["resource_id"], id);
        assert_eq!(response["definition"]["kind"], "Aggregate");
        assert!(describe(catalog.base_context(), &id.replace("aggregate:", "func:")).is_err());
    }

    #[test]
    fn describes_the_canonical_catalog_identity_for_a_quoted_view() {
        // The server cache initializes PostgreSQL contexts only (#1448).
        let project = SchemaProject::new();
        let catalog = sqlite_schema(
            &project,
            r#"
            CREATE TABLE main.Items (id INTEGER);
            CREATE VIEW main."Item.IDs" (item_id) AS SELECT id FROM main.Items;
            CREATE TRIGGER main."audit:ids" INSTEAD OF INSERT ON "Item.IDs"
            BEGIN SELECT 1; END;
            "#,
        );
        let catalog = catalog.base_context();
        let mut resource_id = None;
        let mut trigger_id = None;
        catalog.catalog().local_named_objects(&mut |kind, name| {
            if matches!(kind, NamedCatalogKind::Relation(Kind::View)) {
                assert!(resource_id.is_none());
                resource_id = Some(named_resource_id(kind, "view", name));
            }
            if matches!(kind, NamedCatalogKind::Trigger(_)) {
                assert!(trigger_id.is_none());
                trigger_id = Some(named_resource_id(kind, "trigger", name));
            }
        });
        let Err(error) = describe(catalog, "index:main.item%2Eids") else {
            panic!("a SQLite view must not resolve through an index ID");
        };
        assert_eq!(::serde_json::to_value(error).unwrap()["code"], -32054);
        let Err(error) = describe(catalog, "materialized-view:main.item%2Eids") else {
            panic!("an ordinary SQLite view must not resolve as a materialized view");
        };
        assert_eq!(::serde_json::to_value(error).unwrap()["code"], -32054);
        let resource_id = resource_id.unwrap();
        assert_eq!(resource_id, "view:main.item%2Eids");
        let Ok(response) = describe(catalog, &resource_id) else {
            panic!("expected a description for {resource_id}");
        };
        let response = ::serde_json::to_value(response).unwrap();
        assert_eq!(response["resource_id"], resource_id);
        assert_eq!(response["definition"]["kind"], "View");
        assert_eq!(
            response["definition"]["attributes"]["value"]["triggers"][0]["resource_id"],
            trigger_id.expect("listed trigger"),
        );
        assert_eq!(
            response["alterations"],
            ::serde_json::json!({"status": "present", "value": []})
        );
        assert_eq!(
            response["definition"]["children"]["value"]["columns"][0]["name"],
            "item_id"
        );
    }
}

fn describe_with(
    catalog: &dyn BaseParseContext,
    wire: &str,
    dispatch: impl for<'a> FnOnce(
        &'a ResourceKey,
        ResolvedTarget<'a>,
    ) -> Option<Result<DescribeObjectResponse, JsonRpcError>>,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    let key = ResourceKey::parse(wire)
        .ok_or_else(|| JsonRpcError::describe_error(-32602, "invalid resource ID"))?;
    let resolved = resolve(catalog, &key)?;
    dispatch(&key, resolved).unwrap_or_else(|| {
        Err(JsonRpcError::describe_error(
            -32031,
            "description unavailable for resource kind",
        ))
    })
}

fn assemble<T: DescribeTarget>(
    wire: &str,
    adapter: &T,
) -> Result<DescribeObjectResponse, JsonRpcError>
where
    DescribeDefinition: From<(
        DescribeMetadata<T::Attributes>,
        DescribeMetadata<T::Children>,
    )>,
{
    Ok(DescribeObjectResponse::new(
        wire,
        adapter.creation(),
        adapter.alterations(),
        DescribeDefinition::from((adapter.attributes()?, adapter.children()?)),
        adapter.dependencies(),
        adapter.dependents(),
    ))
}

fn type_reference(
    catalog: &dyn BaseParseContext,
    data_type: &TypeReference,
    declaration: Option<&WithTypmod<TypeReference>>,
) -> DescribeTypeReference {
    let resource_id = type_resource_id(catalog, data_type);
    let (modifiers, encoded_modifier) = if let Some(declaration) = declaration {
        (Some(declaration.arguments().to_vec()), declaration.typmod())
    } else {
        (None, None)
    };
    let display = match data_type.name_in_catalog(catalog) {
        Some(name) if data_type.is_array() == Some(true) => format!("{name}[]"),
        Some(name) => name.to_string(),
        None => data_type.to_string(),
    };
    DescribeTypeReference::new(
        resource_id,
        display,
        data_type.is_array(),
        modifiers,
        encoded_modifier,
    )
}

fn type_resource_id(catalog: &dyn BaseParseContext, data_type: &TypeReference) -> Option<String> {
    data_type
        .name_in_catalog(catalog)
        .filter(|name| catalog.get_type_impl(name).is_some())
        .map(|name| format!("type:{}", resource_name(name)))
}

fn location(statement: &impl GetSourcePathWithSpan) -> Option<DescribeLocation> {
    retained_location(statement.get_source_path_with_span())
}

fn retained_location(source: &SourcePathWithSpan) -> Option<DescribeLocation> {
    let path = source.source_path().to_str()?;
    let span = source.span();
    if path.is_empty() || span.is_empty() {
        return None;
    }
    Some(DescribeLocation::new(
        path,
        span.offset(),
        span.offset() + span.len(),
    ))
}

fn retained_locations<T>(
    history: &[T],
    location_of: impl FnMut(&T) -> Option<DescribeLocation>,
) -> DescribeMetadata<Vec<DescribeLocation>> {
    let locations: Vec<_> = history.iter().filter_map(location_of).collect();
    if history.len() == locations.len() {
        DescribeMetadata::Present(locations)
    } else {
        retained_subset(locations)
    }
}

fn qualified_name(name: &FullName) -> Vec<String> {
    let (catalog, schema, local) = name_order(name);
    [catalog, schema, Some(local)]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect()
}

fn retained_subset<T>(values: Vec<T>) -> DescribeMetadata<Vec<T>> {
    if values.is_empty() {
        DescribeMetadata::NotRetained
    } else {
        DescribeMetadata::Partial(values)
    }
}

fn related_references<'a>(
    catalog: &dyn BaseParseContext,
    described: &DependencyIdentity,
    identities: impl Iterator<Item = &'a DependencyIdentity>,
) -> DescribeMetadata<Vec<DescribeReference>> {
    let described = described.object_identity();
    let mut seen = HashSet::new();
    retained_subset(
        identities
            .map(DependencyIdentity::object_identity)
            .filter_map(|identity| {
                if identity == described || seen.contains(&identity) {
                    return None;
                }
                let reference = reference(catalog, &identity);
                seen.insert(identity);
                reference
            })
            .collect(),
    )
}

const fn relation_token(kind: Kind) -> &'static str {
    match kind {
        Kind::Table | Kind::ForeignTable => "table",
        Kind::View => "view",
        Kind::MaterializedView => "materialized-view",
        Kind::Sequence => "sequence",
        Kind::Index => "index",
        Kind::CompositeType => "type",
    }
}

fn table_resource_id(catalog: &dyn BaseParseContext, id: TableId) -> Option<String> {
    let (name, _) = catalog.get_table_by_id(id)?;
    Some(format!("table:{}", resource_name(name)))
}

fn constraint_reference(
    catalog: &dyn BaseParseContext,
    owner: TableId,
    name: &str,
) -> Option<DescribeConstraintReference> {
    let (relation, table) = catalog.get_table_by_id(owner)?;
    if !table.has_stored_constraint_name(name) {
        return None;
    }
    Some(DescribeConstraintReference::new(
        &format!("table:{}", resource_name(relation)),
        name,
    ))
}

fn reference(
    catalog: &dyn BaseParseContext,
    identity: &DependencyIdentity,
) -> Option<DescribeReference> {
    if let Some(reference) = schema_member::reference(catalog, identity) {
        return Some(reference);
    }
    let global_name;
    let (kind, name) = match identity {
        DependencyIdentity::Constraint(owner, name) => {
            return constraint_reference(catalog, *owner, name).map(DescribeReference::Constraint);
        }
        DependencyIdentity::InlineForeignKey(owner, slot) => {
            return Some(DescribeReference::InlineForeignKey(
                DescribeInlineForeignKeyReference::new(&table_resource_id(catalog, *owner)?, *slot),
            ));
        }
        DependencyIdentity::BoundOperatorClass(_) => {
            return operator_class::reference_id(catalog, identity).map(|id| object_reference(&id));
        }
        DependencyIdentity::OperatorFamily(id) => {
            let key = catalog.operator_family_by_id(*id)?.key();
            return Some(object_reference(&operator_family_member::family_id(key)));
        }
        DependencyIdentity::ForeignTable(id) | DependencyIdentity::ForeignColumn(id, _) => {
            ("table", catalog.foreign_table_binding(*id)?.name())
        }
        DependencyIdentity::Index(id) => ("index", catalog.get_index_by_id(*id)?.sql_name()?),
        DependencyIdentity::Table(id) | DependencyIdentity::ColumnDefault(id, _) => {
            ("table", catalog.get_table_by_id(*id)?.0)
        }
        DependencyIdentity::View(id) | DependencyIdentity::ViewColumnDefault(id, _) => {
            let (name, view) = catalog.get_view_by_id(*id)?;
            (view_resource_kind(view), name)
        }
        DependencyIdentity::TableColumn(id, column) => {
            return table_column_reference(catalog, *id, column);
        }
        DependencyIdentity::ViewColumn(id, column) => {
            return view_column_reference(catalog, *id, column);
        }
        DependencyIdentity::Sequence(id) => ("sequence", catalog.get_sequence_by_id(*id)?.0),
        DependencyIdentity::Type(ty) => ("type", ty.name_in_catalog(catalog)?),
        DependencyIdentity::Operator(id) => {
            return operator_reference(catalog, &catalog.operator_by_id(*id)?);
        }
        DependencyIdentity::ForeignServer(id) => {
            global_name = FullName::from_local_name(catalog.foreign_server_by_id(*id)?.name());
            (ListObjectKind::ForeignServer.resource_token(), &global_name)
        }
        DependencyIdentity::ForeignDataWrapper(id) => {
            global_name =
                FullName::from_local_name(catalog.foreign_data_wrapper_by_id(*id)?.name());
            (
                ListObjectKind::ForeignDataWrapper.resource_token(),
                &global_name,
            )
        }
        DependencyIdentity::TextSearchTemplate(id) => (
            ListObjectKind::TextSearchTemplate.resource_token(),
            catalog.text_search_template_by_id(*id)?.name(),
        ),
        DependencyIdentity::TextSearchDictionary(id) => (
            ListObjectKind::TextSearchDictionary.resource_token(),
            catalog.text_search_dictionary_by_id(*id)?.name(),
        ),
        DependencyIdentity::Tablespace(id) => return TablespaceTarget::reference(catalog, *id),
        DependencyIdentity::AccessMethod(name) => {
            global_name = FullName::from_local_name(name);
            (ListObjectKind::AccessMethod.resource_token(), &global_name)
        }
        DependencyIdentity::Extension(id) => {
            global_name = FullName::from_local_name(catalog.extension_name_by_id(*id)?);
            (ListObjectKind::Extension.resource_token(), &global_name)
        }
        DependencyIdentity::Language(name) => (ListObjectKind::Language.resource_token(), name),
        DependencyIdentity::Routine(identity) => return routine_reference(catalog, identity),
        DependencyIdentity::CompositeRelation(id) | DependencyIdentity::CompositeColumn(id, _) => {
            ("type", catalog.type_name_impl(*id)?)
        }
        DependencyIdentity::Relation(name) => {
            let kind = relation_token(catalog.object_kind(name)?);
            (kind, name)
        }
        DependencyIdentity::Rule(rule) => return rule_reference(catalog, rule),
        DependencyIdentity::Cast(pair) => return Some(cast_reference(catalog, pair)),
        DependencyIdentity::GeneratedColumn(..)
        | DependencyIdentity::Opaque(_)
        | DependencyIdentity::Transform(_)
        | DependencyIdentity::Schema(_)
        | DependencyIdentity::Collation(_)
        | DependencyIdentity::Conversion(_)
        | DependencyIdentity::TextSearchParser(_)
        | DependencyIdentity::TextSearchConfiguration(_)
        | DependencyIdentity::EventTrigger(_)
        | DependencyIdentity::UserMapping(_)
        | DependencyIdentity::OperatorFamilySortMembers(_)
        | DependencyIdentity::InlineCheck(..) => return None,
        DependencyIdentity::Trigger(identity) => return trigger_reference(catalog, identity),
    };
    Some(DescribeReference::Object(DescribeObjectReference::from(
        format!("{kind}:{}", resource_name(name)).as_str(),
    )))
}

fn trigger_reference(
    catalog: &dyn BaseParseContext,
    identity: &::sql_fun_sqlast::sem::TriggerIdentity,
) -> Option<DescribeReference> {
    let trigger = catalog.trigger(identity)?;
    let parent = if trigger.body().function_reference().is_some() {
        Some(trigger.target(catalog)?)
    } else {
        None
    };
    Some(attachment_reference(
        ::sql_fun_sqlast::context::NamedCatalogKind::Trigger(parent),
        ListObjectKind::Trigger,
        trigger.identity().name(),
    ))
}

fn rule_reference(
    catalog: &dyn BaseParseContext,
    rule: &::sql_fun_sqlast::sem::RuleIdentity,
) -> Option<DescribeReference> {
    Some(attachment_reference(
        ::sql_fun_sqlast::context::NamedCatalogKind::Rule(rule.current_target(catalog)?),
        ListObjectKind::Rule,
        rule.name(),
    ))
}

fn attachment_reference(
    kind: ::sql_fun_sqlast::context::NamedCatalogKind<'_>,
    wire: ListObjectKind,
    name: &FullName,
) -> DescribeReference {
    let id = named_resource_id(kind, wire.resource_token(), name);
    object_reference(&id)
}

fn object_reference(id: &str) -> DescribeReference {
    DescribeReference::Object(DescribeObjectReference::from(id))
}

fn table_column_reference(
    catalog: &dyn BaseParseContext,
    id: TableId,
    column: &ColumnName,
) -> Option<DescribeReference> {
    let owner = resource_name(catalog.get_table_by_id(id)?.0);
    Some(DescribeReference::Column(DescribeColumnReference::new(
        &format!("table:{owner}"),
        column.as_str(),
    )))
}

const fn view_resource_kind(view: &View) -> &'static str {
    if view.is_materialized() {
        "materialized-view"
    } else {
        "view"
    }
}

fn view_column_reference(
    catalog: &dyn BaseParseContext,
    id: ViewId,
    column: &ColumnName,
) -> Option<DescribeReference> {
    let (name, view) = catalog.get_view_by_id(id)?;
    let kind = view_resource_kind(view);
    Some(DescribeReference::Column(DescribeColumnReference::new(
        &format!("{kind}:{}", resource_name(name)),
        column.as_str(),
    )))
}

fn cast_reference(catalog: &dyn BaseParseContext, pair: &CastIdentity) -> DescribeReference {
    let id = cast_id(
        &resource_type(Some(pair.source()), catalog),
        &resource_type(Some(pair.target()), catalog),
    );
    DescribeReference::Object(DescribeObjectReference::from(id.as_str()))
}

fn operator_reference(
    catalog: &dyn BaseParseContext,
    identity: &OperatorIdentity,
) -> Option<DescribeReference> {
    let operands = identity.operands();
    let name = identity.name().full_name()?;
    let left = resource_type(operands.left(), catalog);
    let right = resource_type(Some(operands.right()), catalog);
    let id = operator_id(&name, &left, &right);
    Some(DescribeReference::Object(DescribeObjectReference::from(
        id.as_str(),
    )))
}

fn routine_reference(
    catalog: &dyn BaseParseContext,
    identity: &OwnershipIdentity,
) -> Option<DescribeReference> {
    let name = identity.catalog_name(catalog)?;
    let declaration = catalog.exact_routine_definition(identity)?;
    let kind = if declaration.is_procedure() {
        ListObjectKind::Procedure
    } else if declaration.is_aggregate() {
        ListObjectKind::Aggregate
    } else {
        ListObjectKind::Function
    };
    let overload = declaration.overloads().get_at(0)?;
    let id = routine_id(
        kind,
        &name,
        overload.params(),
        overload.ret_type().as_ref(),
        catalog,
    );
    Some(DescribeReference::Object(DescribeObjectReference::from(
        id.as_str(),
    )))
}

#[cfg(test)]
mod tests {
    use crate::{
        json_rpc::JsonRpcError,
        schema_cache::SchemaProject,
        session::describe_object::{DescribeTarget, assemble, describe, describe_with, reference},
    };
    use ::sql_fun_server_api::payloads::{
        DescribeLocation, DescribeMetadata, DescribeReference, DescribeReplicaIdentity,
        DescribeTableAttributes, DescribeTableChildren, DescribeTablePartitioning,
        DescribeTableRowSecurity, DescribeTableStorage,
    };

    use ::sql_fun_sqlast::{
        context::{FrozenBaseContext, dependency::DependencyIdentity},
        names::FullName,
    };

    #[tokio::test]
    async fn describe_procedure_reference_preserves_the_inherited_language_dependent() {
        let project = SchemaProject::new();
        std::fs::write(project.builtin_sql(), r"
            CREATE TYPE pg_catalog.language_handler AS ENUM ('stub');
            CREATE FUNCTION public.handler() RETURNS pg_catalog.language_handler LANGUAGE c AS 'handler';
            CREATE LANGUAGE sample HANDLER public.handler;
            CREATE PROCEDURE public.invoke() LANGUAGE sample AS 'body';
        ").unwrap();
        let schema = project.initialized_schema(&project.service()).await;
        let catalog = schema.base_context();
        let language = DependencyIdentity::Language(FullName::from_local_name("sample"));
        let edges = catalog.catalog().direct_dependents(&language);
        let [edge] = edges.as_slice() else {
            panic!("expected one dependent procedure");
        };
        let Some(DescribeReference::Object(object)) = reference(catalog, edge.dependent()) else {
            panic!("expected a standalone procedure reference");
        };
        assert_eq!(object.resource_id(), "proc:public.invoke:0:!");
        assert!(describe(catalog, object.resource_id()).is_ok());
        let Err(error) = describe(catalog, "language:sample") else {
            panic!("language descriptions have no provider");
        };
        assert_eq!(::serde_json::to_value(error).unwrap()["code"], -32031);
    }

    #[tokio::test]
    async fn describe_operator_class_reference_preserves_the_family_dependent() {
        let project = SchemaProject::new();
        std::fs::write(project.builtin_sql(), r#"
            CREATE ACCESS METHOD "test.am" TYPE INDEX HANDLER idx;
            CREATE SCHEMA original;
            CREATE OPERATOR CLASS original."my.class" FOR TYPE integer USING "test.am" AS STORAGE integer;
            ALTER SCHEMA original RENAME TO moved;
            CREATE SCHEMA original;
            CREATE OPERATOR CLASS original."my.class" FOR TYPE integer USING "test.am" AS STORAGE integer;
        "#).unwrap();
        let schema = project.initialized_schema(&project.service()).await;
        let catalog = schema.base_context();
        let key = ::sql_fun_sqlast::sem::OperatorFamilyKey::new(
            FullName::with_schema("moved", "my.class"),
            "test.am",
        );
        let family =
            DependencyIdentity::OperatorFamily(catalog.catalog().operator_family_id(&key).unwrap());
        let Some(DescribeReference::Object(family_ref)) = reference(catalog, &family) else {
            panic!("expected a family resource");
        };
        assert_eq!(
            family_ref.resource_id(),
            "operator-family:moved.my%2Eclass:test%2Eam"
        );
        let edges = catalog.catalog().direct_dependents(&family);
        let [edge] = edges.as_slice() else {
            panic!("expected one dependent class")
        };
        let Some(DescribeReference::Object(object)) = reference(catalog, edge.dependent()) else {
            panic!("expected a class resource");
        };
        assert_eq!(
            object.resource_id(),
            "operator-class:moved.my%2Eclass:test%2Eam"
        );
        assert!(describe(catalog, object.resource_id()).is_ok());
    }

    const PARTITION_SUBTREE: &str = "
        CREATE TABLE public.p(i int4) PARTITION BY LIST(i);
        CREATE INDEX pi ON public.p(i);
        CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
        CREATE TRIGGER audit BEFORE INSERT ON public.p FOR EACH ROW EXECUTE FUNCTION public.audit();
        CREATE TABLE public.c(i int4) PARTITION BY LIST(i);
        CREATE TABLE public.leaf PARTITION OF public.c FOR VALUES IN (1);
        CREATE INDEX leaf_existing ON public.leaf(i);
        CREATE TABLE public.second PARTITION OF public.c FOR VALUES IN (2);
        ALTER TABLE public.p ATTACH PARTITION public.c FOR VALUES IN (1);
        ";

    #[tokio::test]
    async fn describe_foreign_partition() {
        use crate::test_helpers::trigger_project;
        let project = trigger_project();
        std::fs::write(project.builtin_sql(), "
            CREATE FOREIGN DATA WRAPPER wrapper;
            CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
            CREATE TABLE public.p(i int4) PARTITION BY LIST(i);
            CREATE SCHEMA original;
            CREATE FOREIGN TABLE original.f(i int4) SERVER srv;
            ALTER SCHEMA original RENAME TO moved;
            CREATE SCHEMA original;
            CREATE FOREIGN TABLE original.f(i int4) SERVER srv;
            CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
            CREATE TRIGGER audit BEFORE INSERT ON public.p FOR EACH ROW EXECUTE FUNCTION public.audit();
            CREATE TRIGGER local_row BEFORE INSERT ON moved.f FOR EACH ROW EXECUTE FUNCTION public.audit();
            ALTER TABLE public.p ATTACH PARTITION moved.f FOR VALUES IN (1);
        ").unwrap();
        let service = project.service();
        let before = project.initialized_schema(&service).await;
        let after = project
            .initialized_schema_with_sql(&service, "ALTER TABLE public.p DETACH PARTITION moved.f;")
            .await;
        for (catalog, attached) in [(after.base_context(), false), (before.base_context(), true)] {
            let read = |id: &str| {
                ::serde_json::to_value(
                    describe(catalog, id).unwrap_or_else(|_| panic!("missing {id}")),
                )
                .unwrap()
            };
            let parent = read("table:public.p");
            let child = read("table:moved.f");
            let links = |object: &::serde_json::Value| {
                object["definition"]["children"]["value"]["links"].clone()
            };
            assert_eq!(
                links(&child)["partition_parent"].as_str(),
                if attached {
                    Some("table:public.p")
                } else {
                    None
                }
            );
            assert_eq!(
                links(&parent)["partition_children"],
                if attached {
                    ::serde_json::json!(["table:moved.f"])
                } else {
                    ::serde_json::json!([])
                }
            );
            for (object, category, target) in [
                (&child, "dependencies", "table:public.p"),
                (&parent, "dependents", "table:moved.f"),
            ] {
                assert_eq!(
                    object[category]["value"]
                        .as_array()
                        .is_some_and(|refs| refs.iter().any(|item| item["resource_id"] == target)),
                    attached
                );
            }
            let clone = "trigger:moved.f:public.audit";
            assert_eq!(
                links(&child)["triggers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id == clone),
                attached
            );
            if attached {
                assert_eq!(
                    read(clone)["definition"]["attributes"]["value"]["partition_parent"]["resource_id"],
                    "trigger:public.p:public.audit"
                );
            } else {
                assert!(describe(catalog, clone).is_err());
            }
            assert!(read("trigger:moved.f:moved.local_row")["definition"]["attributes"]["value"]["partition_parent"].is_null());
        }
    }

    #[tokio::test]
    async fn describe_partition_associations() {
        use crate::test_helpers::trigger_project;
        let project = trigger_project();
        std::fs::write(project.builtin_sql(), PARTITION_SUBTREE).unwrap();
        let service = project.service();
        let before = project.initialized_schema(&service).await;
        let after = project
            .initialized_schema_with_sql(
                &service,
                "ALTER TABLE public.p DETACH PARTITION public.c;",
            )
            .await;
        let read = |catalog: &FrozenBaseContext, id: &str| {
            ::serde_json::to_value(describe(catalog, id).unwrap_or_else(|_| panic!("missing {id}")))
                .unwrap()
        };
        let attached = before.base_context();
        let detached = after.base_context();
        let links = |catalog: &FrozenBaseContext, id: &str| {
            read(catalog, id)["definition"]["children"]["value"]["links"].clone()
        };
        assert_eq!(
            links(attached, "table:public.c")["partition_parent"],
            "table:public.p"
        );
        assert_eq!(
            links(attached, "table:public.p")["partition_children"],
            ::serde_json::json!(["table:public.c"])
        );
        assert_eq!(
            links(attached, "table:public.p")["inheritance_children"],
            ::serde_json::json!([])
        );
        for (catalog, expected) in [(attached, true), (detached, false)] {
            for (id, category, target) in [
                ("table:public.c", "dependencies", "table:public.p"),
                ("table:public.p", "dependents", "table:public.c"),
            ] {
                let found = read(catalog, id)[category]["value"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(|item| item["resource_id"] == target));
                assert_eq!(found, expected, "{id} {category}");
            }
        }
        let index = "index:public.c_i_idx";
        for catalog in [attached, detached] {
            for leaf in ["index:public.leaf_existing", "index:public.second_i_idx"] {
                assert_eq!(
                    read(catalog, leaf)["definition"]["attributes"]["value"]["partition_parent"]["resource_id"],
                    index
                );
            }
        }
        let trigger = "trigger:public.c:public.audit";
        for (id, parent) in [
            (index, "index:public.pi"),
            (trigger, "trigger:public.p:public.audit"),
            ("trigger:public.leaf:public.audit", trigger),
        ] {
            assert_eq!(
                read(attached, id)["definition"]["attributes"]["value"]["partition_parent"]["resource_id"],
                parent
            );
        }
        assert!(links(detached, "table:public.c")["partition_parent"].is_null());
        assert!(
            read(detached, index)["definition"]["attributes"]["value"]["partition_parent"]
                .is_null()
        );
        assert!(describe(detached, trigger).is_err());
        assert!(describe(detached, "trigger:public.leaf:public.audit").is_err());
        let conflict = project
            .initialized_schema_with_sql(
                &service,
                "
                ALTER TABLE public.p DETACH PARTITION public.c;
                CREATE TRIGGER audit BEFORE INSERT ON public.leaf FOR EACH ROW EXECUTE FUNCTION public.audit();
                ALTER TABLE public.p ATTACH PARTITION public.c FOR VALUES IN (1);
                ",
            )
            .await;
        let catalog = conflict.base_context();
        assert!(
            conflict
                .analysis()
                .diagnostics()
                .iter()
                .any(|layer| !layer.problems().is_empty())
        );
        assert!(links(catalog, "table:public.c")["partition_parent"].is_null());
        assert!(describe(catalog, trigger).is_err());
        assert!(
            read(catalog, "trigger:public.leaf:public.audit")["definition"]["attributes"]["value"]
                ["partition_parent"]
                .is_null()
        );
    }

    #[tokio::test]
    async fn describe_table_associations() {
        let project = SchemaProject::new();
        std::fs::write(
            project.builtin_sql(),
            r"
            CREATE FOREIGN DATA WRAPPER wrapper;
            CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
            CREATE FOREIGN TABLE public.remote_parent (a int4) SERVER srv;
            CREATE TABLE public.local_child () INHERITS (public.remote_parent);
            CREATE TABLE public.p (a int4);
            CREATE TABLE public.q (a int4);
            CREATE TABLE public.c () INHERITS (public.p);
            CREATE TABLE public.d () INHERITS (public.q, public.p);
            ALTER TABLE public.c INHERIT public.q;
            ALTER TABLE public.c NO INHERIT public.p;
            CREATE TYPE public.t AS (a int4);
            CREATE TYPE public.u AS (a int4);
            CREATE TABLE public.x (a int4);
            ALTER TABLE public.x OF public.t;
            ALTER TABLE public.x OF public.u;
            CREATE TABLE public.y OF public.t;
            ALTER TABLE public.y NOT OF;
        ",
        )
        .unwrap();
        let service = project.service();
        let before = project.initialized_schema(&service).await;
        let schema = project
            .initialized_schema_with_sql(
                &service,
                "
            ALTER TABLE public.c NO INHERIT public.q, NO INHERIT public.p;
            ALTER TABLE public.x NOT OF, NOT OF;
        ",
            )
            .await;
        assert!(
            !schema
                .analysis()
                .diagnostics()
                .iter()
                .all(|layer| layer.problems().is_empty())
        );
        let description = |catalog: &FrozenBaseContext, id: &str| {
            ::serde_json::to_value(describe(catalog, id).unwrap_or_else(|_| panic!("missing {id}")))
                .unwrap()
        };
        let read = |id: &str| description(schema.base_context(), id);
        for id in [
            "table:public.c",
            "table:public.q",
            "table:public.p",
            "table:public.x",
            "type:public.u",
        ] {
            assert_eq!(description(before.base_context(), id), read(id));
        }
        let links = |id: &str| read(id)["definition"]["children"]["value"]["links"].clone();
        assert_eq!(
            links("table:public.d")["inheritance_parents"],
            ::serde_json::json!(["table:public.q", "table:public.p"])
        );
        assert_eq!(
            links("table:public.c")["inheritance_parents"],
            ::serde_json::json!(["table:public.q"])
        );
        assert_eq!(
            links("table:public.p")["inheritance_children"],
            ::serde_json::json!(["table:public.d"])
        );
        assert_eq!(
            links("table:public.q")["inheritance_children"],
            ::serde_json::json!(["table:public.d", "table:public.c"])
        );
        assert_eq!(
            links("table:public.x")["of_type"]["resource_id"],
            "type:public.u"
        );
        let has = |id, category: &str, target| {
            read(id)[category]["value"]
                .as_array()
                .is_some_and(|refs| refs.iter().any(|item| item["resource_id"] == target))
        };
        assert!(has("type:public.u", "dependents", "table:public.x"));
        assert!(!has("type:public.t", "dependents", "table:public.x"));
        assert!(!has("type:public.t", "dependents", "table:public.y"));
        assert!(has("table:public.x", "dependencies", "type:public.u"));
        assert!(has("table:public.q", "dependents", "table:public.c"));
        assert!(!has("table:public.p", "dependents", "table:public.c"));
        assert_eq!(
            links("table:public.remote_parent")["inheritance_children"],
            ::serde_json::json!(["table:public.local_child"])
        );
        assert_eq!(
            links("table:public.local_child")["inheritance_parents"],
            ::serde_json::json!(["table:public.remote_parent"])
        );
        assert!(links("table:public.y")["of_type"].is_null());
    }

    struct RetainedTable;

    impl DescribeTarget for RetainedTable {
        type Attributes = DescribeTableAttributes;
        type Children = DescribeTableChildren;

        fn creation(&self) -> DescribeMetadata<DescribeLocation> {
            DescribeMetadata::Present(DescribeLocation::new("registry.sql", 0, 44))
        }

        fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
            DescribeMetadata::Present(vec![])
        }

        fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
            Ok(DescribeMetadata::Present(DescribeTableAttributes::new(
                false,
                DescribeTablePartitioning::new(false, false),
                DescribeTableRowSecurity::new(false, false),
                None,
                DescribeTableStorage::new(None, DescribeReplicaIdentity::Default),
            )))
        }

        fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
            Ok(DescribeMetadata::NotRetained)
        }

        fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
            DescribeMetadata::Partial(vec![])
        }

        fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
            DescribeMetadata::Present(vec![])
        }
    }

    #[test]
    fn assembles_all_typed_metadata_categories() {
        let Ok(description) = assemble("table:public.retained", &RetainedTable) else {
            panic!("expected the shared envelope");
        };
        let reply = ::serde_json::to_value(description).unwrap();
        assert_eq!(
            reply,
            ::serde_json::json!({
                "resource_id": "table:public.retained",
                "creation": {"status": "present", "value": {"path": "registry.sql", "start": 0, "end": 44}},
                "alterations": {"status": "present", "value": []},
                "definition": {
                    "kind": "Table",
                    "attributes": {"status": "present", "value": {"temporary": false, "partitioned": false, "partition": false, "row_security_enabled": false, "row_security_forced": false, "owner": null, "storage": {"clustered_on": null, "replica_identity": {"mode": "default"}}}},
                    "children": {"status": "not_retained"}
                },
                "dependencies": {"status": "partial", "value": []},
                "dependents": {"status": "present", "value": []}
            })
        );
    }

    #[tokio::test]
    async fn resolved_resource_without_selected_adapter_returns_explicit_error() {
        let project = SchemaProject::new();
        let schema = project.initialized_schema(&project.service()).await;
        let Err(error) = describe_with(schema.base_context(), "table:public.retained", |_, _| None)
        else {
            panic!("expected unavailable adapter error");
        };
        assert_eq!(::serde_json::to_value(error).unwrap()["code"], -32031);
    }
}

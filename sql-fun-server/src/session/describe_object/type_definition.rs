//! Project retained type metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, location, privilege, reference, retained_subset, type_reference,
        type_resource_id,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeObjectReference, DescribePhysicalTypeLayout,
    DescribePhysicalTypeProperties, DescribeReference, DescribeTypeAttributes,
    DescribeTypeChildren, DescribeTypeCollation, DescribeTypeField, DescribeTypeForm,
    DescribeTypeStorage,
};
use ::sql_fun_sqlast::{
    catalog_objects::Type,
    context::{ParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{
        BuiltinTypeDefinition, CompositeFieldDefinition, CreateCompositeType, CreateDomain,
        DeclarationCollation, TableId, TypeCategory, TypeKind, TypeReference, TypeStorage,
    },
};
use std::collections::HashSet;

pub(super) struct TypeTarget<'a, C: ParseContext> {
    catalog: &'a C,
    name: &'a FullName,
    definition: &'a Type,
}

impl<'a, C: ParseContext> TypeTarget<'a, C> {
    pub(super) const fn new(catalog: &'a C, name: &'a FullName, definition: &'a Type) -> Self {
        Self {
            catalog,
            name,
            definition,
        }
    }

    fn array_element(&self) -> Option<TypeReference> {
        if self.definition.as_builtin().is_some() {
            self.catalog
                .array_type_by_catalog_name(self.name)
                .map(|array| array.element_type())
        } else {
            self.definition.array_element().cloned()
        }
    }

    fn relation_reference(&self, id: TableId) -> Option<DescribeObjectReference> {
        match reference(self.catalog, &DependencyIdentity::Table(id))? {
            DescribeReference::Object(object) => Some(object),
            _ => None,
        }
    }

    fn properties(&self, collatable: Option<bool>) -> DescribePhysicalTypeProperties {
        let layout = if let Some(layout) = self.definition.physical_layout()
            && let (Some(length), Some(alignment), Some(by_value)) =
                (layout.length(), layout.alignment(), layout.by_value())
        {
            Some(DescribePhysicalTypeLayout::new(length, alignment, by_value))
        } else {
            None
        };
        let storage = self.definition.storage().map(|storage| match storage {
            TypeStorage::Plain => DescribeTypeStorage::Plain,
            TypeStorage::External => DescribeTypeStorage::External,
            TypeStorage::Extended => DescribeTypeStorage::Extended,
            TypeStorage::Main => DescribeTypeStorage::Main,
        });
        DescribePhysicalTypeProperties::new(collatable, layout, storage)
    }

    fn form(&self) -> DescribeTypeForm {
        let ty = self.definition;
        match ty.kind() {
            TypeKind::Builtin => self.builtin_form(ty.as_builtin().expect("builtin type")),
            TypeKind::Base => self.base_form(ty.as_base().expect("base type")),
            TypeKind::Shell => DescribeTypeForm::Shell,
            TypeKind::Enum => DescribeTypeForm::Enum,
            TypeKind::Composite => DescribeTypeForm::Composite,
            TypeKind::Domain => self.domain_form(ty.as_domain().expect("domain type")),
            TypeKind::Array => self.array_form(ty.as_array().expect("array type").element()),
            TypeKind::TableRef => {
                self.relation_row_form(*ty.as_table_ref().expect("table row type"))
            }
            TypeKind::ImplicitComposite => DescribeTypeForm::ImplicitComposite,
        }
    }

    fn builtin_form(&self, definition: &BuiltinTypeDefinition) -> DescribeTypeForm {
        let array_name = self.catalog.builtin_array_catalog_name(self.name);
        let element = self.array_element();
        DescribeTypeForm::builtin(
            self.properties(definition.collatable()),
            definition.alterable_base(),
            array_name.map(|name| name.to_string()).as_deref(),
            element
                .as_ref()
                .map(|ty| type_reference(self.catalog, ty, None)),
        )
    }

    fn base_form(&self, definition: &BuiltinTypeDefinition) -> DescribeTypeForm {
        DescribeTypeForm::base(self.properties(definition.collatable()))
    }

    fn domain_form(&self, domain: &CreateDomain) -> DescribeTypeForm {
        let requested = domain.requested_base();
        let base = domain
            .base_type()
            .map(|ty| type_reference(self.catalog, ty, requested));
        DescribeTypeForm::domain(
            base,
            requested.map(|ty| ty.value().to_string()).as_deref(),
            collation(domain.declaration_collation()),
        )
    }

    fn array_form(&self, element: &TypeReference) -> DescribeTypeForm {
        DescribeTypeForm::array(type_reference(self.catalog, element, None))
    }

    fn relation_row_form(&self, relation: TableId) -> DescribeTypeForm {
        let Some((name, _)) = self.catalog.get_table_by_id(relation) else {
            return DescribeTypeForm::relation_row("", None);
        };
        let reference = self.relation_reference(relation);
        DescribeTypeForm::relation_row(
            &name.to_string(),
            reference.as_ref().map(DescribeObjectReference::resource_id),
        )
    }

    fn relation_row_creation(&self, relation: TableId) -> DescribeMetadata<DescribeLocation> {
        if let Some((_, table)) = self.catalog.get_table_by_id(relation)
            && let Some(source) = location(table)
        {
            DescribeMetadata::Present(source)
        } else {
            DescribeMetadata::NotRetained
        }
    }

    fn composite_children(&self, composite: &CreateCompositeType) -> DescribeTypeChildren {
        let fields = composite
            .fields()
            .map(|field| self.describe_field(field))
            .collect();
        DescribeTypeChildren::composite(fields)
    }

    fn describe_field(&self, field: &CompositeFieldDefinition) -> DescribeTypeField {
        let requested = field.requested_type();
        let ty = field.get_type();
        DescribeTypeField::new(
            field.name(),
            ty.as_ref()
                .map(|ty| type_reference(self.catalog, ty, requested)),
            requested.map(|ty| ty.value().to_string()).as_deref(),
            field.not_null(),
            collation(field.declaration_collation()),
        )
    }

    fn referenced_types(&self) -> Vec<TypeReference> {
        if let Some(domain) = self.definition.as_domain() {
            domain.base_type().cloned().into_iter().collect()
        } else if let Some(composite) = self.definition.as_composite() {
            composite
                .fields()
                .filter_map(CompositeFieldDefinition::get_type)
                .collect()
        } else {
            self.array_element().into_iter().collect()
        }
    }
}

fn collation(declaration: &DeclarationCollation) -> Option<DescribeTypeCollation> {
    let lookup = declaration.lookup()?;
    Some(DescribeTypeCollation::new(
        &lookup.requested().to_string(),
        lookup.resolved_name().map(ToString::to_string).as_deref(),
    ))
}

impl<C: ParseContext> DescribeTarget for TypeTarget<'_, C> {
    type Attributes = DescribeTypeAttributes;
    type Children = DescribeTypeChildren;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        if self.definition.as_builtin().is_some() {
            DescribeMetadata::Absent
        } else if let Some(relation) = self.definition.as_table_ref() {
            self.relation_row_creation(*relation)
        } else {
            DescribeMetadata::NotRetained
        }
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        // Applied type alteration provenance is tracked in #1460.
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let owner = if let Some(owner) = self.definition.owner() {
            owner.name().or(owner.session_keyword())
        } else {
            None
        };
        let privileges = self
            .definition
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect();
        let attributes = DescribeTypeAttributes::new(
            self.form(),
            self.definition
                .category(self.catalog)
                .map(TypeCategory::code),
            owner,
            privileges,
        );
        // The catalog retains only a subset of these SQL definitions.
        Ok(
            if self.definition.as_base().is_some() || self.definition.as_domain().is_some() {
                DescribeMetadata::Partial(attributes)
            } else {
                DescribeMetadata::Present(attributes)
            },
        )
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(if let Some(definition) = self.definition.as_enum() {
            DescribeMetadata::Present(DescribeTypeChildren::enumeration(definition.labels()))
        } else if let Some(composite) = self.definition.as_composite() {
            DescribeMetadata::Present(self.composite_children(composite))
        } else if self.definition.as_domain().is_some() || self.definition.as_builtin().is_some() {
            DescribeMetadata::NotRetained
        } else {
            DescribeMetadata::Absent
        })
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let mut seen = HashSet::new();
        let references = if let Some(relation) = self.definition.as_table_ref() {
            self.relation_reference(*relation)
                .map(DescribeReference::Object)
                .into_iter()
                .collect()
        } else {
            self.referenced_types()
                .iter()
                // An array-qualified reference uses its element's ID for display.
                // That ID would identify the wrong endpoint for a direct edge.
                .filter(|ty| ty.is_array() != Some(true))
                .filter_map(|ty| type_resource_id(self.catalog, ty))
                .filter(|id| seen.insert(id.clone()))
                .map(|id| DescribeReference::Object(DescribeObjectReference::from(id.as_str())))
                .collect::<Vec<_>>()
        };
        retained_subset(references)
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        if self.definition.as_composite().is_none() {
            return DescribeMetadata::NotRetained;
        }
        let Some(id) = self.catalog.type_id_impl(self.name) else {
            return DescribeMetadata::NotRetained;
        };
        let target = DependencyIdentity::Type(TypeReference::bound(id, false));
        retained_subset(
            self.catalog
                .registered_dependents(&target)
                .iter()
                .map(::sql_fun_sqlast::context::dependency::DependencyRegistration::dependent)
                .filter(|id| {
                    matches!(
                        id,
                        DependencyIdentity::Table(_) | DependencyIdentity::TableColumn(..)
                    )
                })
                .filter_map(|id| reference(self.catalog, id))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "sqlite")]
    use crate::session::describe_object::describe;
    #[cfg(feature = "sqlite")]
    use crate::test_helpers::sqlite_schema;
    use crate::{schema_cache::SchemaProject, test_helpers::heavy};

    #[tokio::test(flavor = "multi_thread")]
    async fn describe_type_round_trips_listed_definitions() {
        let project = SchemaProject::new();
        std::fs::write(
            project.builtin_sql(),
            "CREATE TABLE public.original (id int4);",
        )
        .unwrap();
        std::fs::write(
            project.builtin_sql().with_file_name("pg_type.json"),
            r#"[{"schema":"pg_catalog","name":"int4","collatable":false,"category":"N",
                "array_name":{"schema":"pg_catalog","name":"_int4"}},
                {"schema":"pg_catalog","name":"varchar","collatable":true,"category":"S"}]"#,
        )
        .unwrap();
        let request = project.rpc_request(
            r#"
            CREATE SCHEMA other;
            CREATE TYPE public."Item:State" AS ENUM ('opened', 'closed');
            CREATE TYPE other."Item:State" AS ENUM ('other');
            CREATE TYPE "fixture.db".public."Item.Spec" AS (state public."Item:State", count int4);
            CREATE DOMAIN public.item_label AS varchar(12) COLLATE pg_catalog."default";
            CREATE TYPE public.pending;
            CREATE TYPE public.custom;
            CREATE TYPE public.custom (INPUT = custom_in, OUTPUT = custom_out, INTERNALLENGTH = 4);
            ALTER TABLE public.original RENAME TO current_item;
            "#,
        );
        let mut connection = heavy::Connection::start(4096, 2).await;
        connection.authenticate().await;
        let initialized = connection.rpc("initialize_schema_context", &request).await;
        let context = &initialized["result"]["context_handle"];
        let listed = connection
            .rpc(
                "list_object",
                &::serde_json::json!({"context_handle": context, "object_kinds": ["Type"]}),
            )
            .await;
        let items = listed["result"]["items"].as_array().unwrap();
        for (expected, form) in [
            ("type:public.Item%3AState", "enum"),
            ("type:other.Item%3AState", "enum"),
            ("type:fixture%2Edb.public.Item%2ESpec", "composite"),
            ("type:public.item_label", "domain"),
            ("type:public.pending", "shell"),
            ("type:public.custom", "base"),
            ("type:public.current_item", "relation_row"),
        ] {
            let id = &items
                .iter()
                .find(|item| item["resource_id"] == expected)
                .unwrap_or_else(|| {
                    panic!("missing {expected} in {listed}, initialization: {initialized}")
                })["resource_id"];
            let reply = connection
                .rpc(
                    "describe_object",
                    &::serde_json::json!({"context_handle": context, "resource_id": id}),
                )
                .await;
            let result = &reply["result"];
            assert_eq!(&result["resource_id"], id, "{reply}");
            assert_eq!(result["definition"]["kind"], "Type");
            assert_eq!(result["alterations"]["status"], "not_retained");
            assert_eq!(result["dependents"]["status"], "not_retained");
            let attributes = &result["definition"]["attributes"]["value"];
            assert_eq!(attributes["form"]["form"], form);
            assert_retained_type(expected, result);
        }
        for (id, code) in [
            ("type:public.original", -32054),
            ("type:public.bad%QQ", -32602),
        ] {
            let reply = connection
                .rpc(
                    "describe_object",
                    &::serde_json::json!({"context_handle": context, "resource_id": id}),
                )
                .await;
            assert_eq!(reply["error"]["code"], code, "{reply}");
        }
        assert_builtin_type_is_visible(&mut connection, request, context).await;
        connection.end_requests().await;
        connection.finish().await.unwrap();
    }

    fn assert_retained_type(expected: &str, result: &::serde_json::Value) {
        let attributes = &result["definition"]["attributes"]["value"];
        let children = &result["definition"]["children"]["value"];
        match expected {
            "type:public.Item%3AState" => {
                assert_eq!(attributes["category"], "E");
                assert_eq!(
                    children["labels"],
                    ::serde_json::json!(["opened", "closed"])
                );
            }
            "type:other.Item%3AState" => {
                assert_eq!(children["labels"], ::serde_json::json!(["other"]));
            }
            "type:fixture%2Edb.public.Item%2ESpec" => {
                assert_eq!(children["fields"][0]["name"], "state");
                assert_eq!(
                    children["fields"][0]["sql_type"]["resource_id"],
                    "type:public.Item%3AState"
                );
                assert_eq!(children["fields"][1]["name"], "count");
                assert_eq!(result["dependencies"]["status"], "partial");
                assert_eq!(result["dependencies"]["value"].as_array().unwrap().len(), 2);
            }
            "type:public.item_label" => {
                assert_eq!(result["definition"]["attributes"]["status"], "partial");
                assert_eq!(result["definition"]["children"]["status"], "not_retained");
                assert_eq!(
                    attributes["form"]["base_type"]["resource_id"],
                    "type:pg_catalog.varchar"
                );
                assert_eq!(
                    attributes["form"]["base_type"]["modifiers"],
                    ::serde_json::json!(["12"])
                );
                assert_eq!(attributes["form"]["base_type"]["encoded_modifier"], 16);
                assert!(attributes["form"]["collation"]["resolved"].is_string());
                assert_eq!(
                    result["dependencies"]["value"][0]["resource_id"],
                    "type:pg_catalog.varchar"
                );
            }
            "type:public.pending" => {
                assert!(attributes["category"].is_null());
                assert_eq!(result["creation"]["status"], "not_retained");
            }
            "type:public.custom" => {
                assert_eq!(attributes["form"]["properties"]["layout"]["length"], 4);
            }
            "type:public.current_item" => {
                assert_eq!(
                    attributes["form"]["resource_id"],
                    "table:public.current_item"
                );
                assert_eq!(result["creation"]["status"], "present");
            }
            _ => unreachable!(),
        }
    }

    async fn assert_builtin_type_is_visible(
        connection: &mut heavy::Connection,
        mut builtin_request: ::serde_json::Value,
        context: &::serde_json::Value,
    ) {
        builtin_request["schema_level"] = ::serde_json::json!("builtin");
        let builtin_context = connection
            .rpc("initialize_schema_context", &builtin_request)
            .await;
        let builtin_context = &builtin_context["result"]["context_handle"];
        let builtin_types = connection
            .rpc(
                "list_object",
                &::serde_json::json!({"context_handle": builtin_context, "object_kinds": ["Type"]}),
            )
            .await;
        let int_id = &builtin_types["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["resource_id"] == "type:pg_catalog.int4")
            .unwrap()["resource_id"];
        for handle in [builtin_context, context] {
            let builtin = connection
                .rpc(
                    "describe_object",
                    &::serde_json::json!({"context_handle": handle, "resource_id": int_id}),
                )
                .await;
            assert_eq!(&builtin["result"]["resource_id"], int_id, "{builtin}");
            assert_eq!(
                builtin["result"]["creation"]["status"], "absent",
                "{builtin}"
            );
            let attributes = &builtin["result"]["definition"]["attributes"]["value"];
            assert_eq!(attributes["form"]["form"], "builtin");
            assert_eq!(attributes["category"], "N");
            assert_eq!(attributes["form"]["array_catalog_name"], "pg_catalog._int4");
        }
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_description_has_no_postgres_category() {
        let project = SchemaProject::new();
        std::fs::write(
            project.builtin_sql().with_file_name("pg_type.json"),
            r#"[{"schema":"pg_catalog","name":"int4","collatable":false,"category":"N"}]"#,
        )
        .unwrap();
        let catalog = sqlite_schema(&project, "CREATE TABLE main.items (id INTEGER);");
        let Ok(description) = describe(catalog.base_context(), "type:pg_catalog.int4") else {
            panic!("expected a description for the synthetic builtin type");
        };
        let description = ::serde_json::to_value(description).unwrap();
        let attributes = &description["definition"]["attributes"]["value"];
        assert_eq!(attributes["form"]["form"], "builtin");
        assert!(attributes["category"].is_null());
    }
}

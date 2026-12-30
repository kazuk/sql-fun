//! Describe installed schema state without enumerating its namespace.
use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, privilege, reference, related_references, retained_subset,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeSchemaAttributes,
};
use ::sql_fun_sqlast::{
    ast::ObjectKind,
    catalog_objects::Schema,
    context::{
        BaseParseContext, ExtensionId,
        dependency::{DependencyIdentity, DependencyRegistration},
    },
    names::FullName,
    sem::OwnershipIdentity,
};

pub(super) struct SchemaTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    schema: &'a Schema,
    name: &'a str,
    extension: Option<ExtensionId>,
}

impl<'a> SchemaTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        schema: &'a Schema,
    ) -> Self {
        let member = OwnershipIdentity::named(ObjectKind::SCHEMA, name);
        Self {
            catalog,
            schema,
            name: name.name().as_str(),
            extension: catalog.extension_membership_id(&member),
        }
    }
}

impl DescribeTarget for SchemaTarget<'_> {
    type Attributes = DescribeSchemaAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let owner = if let Some(value) = self.schema.owner() {
            privilege::owner(value)
        } else {
            None
        };
        let privileges = self
            .schema
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect();
        let extension = if let Some(id) = self.extension {
            self.catalog.extension_name_by_id(id).map(str::to_owned)
        } else {
            None
        };
        Ok(DescribeMetadata::Present(DescribeSchemaAttributes::new(
            self.name.to_owned(),
            owner,
            privileges,
            self.catalog.schema_comment(self.name).map(str::to_owned),
            extension,
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Absent)
    }

    // The dependency graph has no schema endpoint. Membership is retained separately.
    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let Some(id) = self.extension else {
            return DescribeMetadata::NotRetained;
        };
        let extension = DependencyIdentity::Extension(id);
        retained_subset(reference(self.catalog, &extension).into_iter().collect())
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let schema = DependencyIdentity::Schema(self.name.to_owned());
        related_references(
            self.catalog,
            &schema,
            self.catalog
                .registered_dependents(&schema)
                .iter()
                .map(DependencyRegistration::dependent),
        )
    }
}

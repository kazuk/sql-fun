//! Project a schema declaration without enumerating its current namespace.
use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, privilege, qualified_name, reference, retained_subset,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeSchemaAttributes,
    DescribeSchemaElement,
};
use ::sql_fun_sqlast::{
    ast::ObjectKind,
    catalog_objects::Schema,
    context::{BaseParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{OwnershipIdentity, SemAst},
};

pub(super) struct SchemaTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    schema: &'a Schema,
    extension: Option<&'a str>,
}

impl<'a> SchemaTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        name: &FullName,
        schema: &'a Schema,
    ) -> Self {
        let member = OwnershipIdentity::named(ObjectKind::SCHEMA, name);
        Self {
            catalog,
            schema,
            extension: catalog.extension_membership(&member),
        }
    }
}

impl DescribeTarget for SchemaTarget<'_> {
    type Attributes = DescribeSchemaAttributes;
    type Children = Vec<DescribeSchemaElement>;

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
        Ok(DescribeMetadata::Present(DescribeSchemaAttributes::new(
            self.schema.name().to_owned(),
            self.schema.if_not_exists(),
            owner,
            privileges,
            self.catalog
                .schema_comment(self.schema.name())
                .map(str::to_owned),
            self.extension.map(str::to_owned),
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        let elements: Vec<_> = self
            .schema
            .elements()
            .iter()
            .map(|statement| element(self.catalog, statement))
            .collect();
        let incomplete = elements.iter().any(|item| match item {
            DescribeSchemaElement::Unknown => true,
            DescribeSchemaElement::Trigger(trigger) => trigger.relation().is_none(),
            _ => false,
        });
        if incomplete {
            Ok(DescribeMetadata::Partial(elements))
        } else {
            Ok(DescribeMetadata::Present(elements))
        }
    }

    // The dependency graph has no schema endpoint. Membership is retained separately.
    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let Some(name) = self.extension else {
            return DescribeMetadata::NotRetained;
        };
        let extension = DependencyIdentity::Extension(name.to_owned());
        retained_subset(reference(self.catalog, &extension).into_iter().collect())
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        DescribeMetadata::NotRetained
    }
}

fn element(catalog: &dyn BaseParseContext, statement: &SemAst) -> DescribeSchemaElement {
    use self::DescribeSchemaElement as Element;
    match statement {
        SemAst::CreateTable(table) => Element::table(qualified_name(table.name().full_name())),
        SemAst::CreateView(view) => Element::view(qualified_name(view.name())),
        SemAst::CreateSequence(sequence) => Element::sequence(qualified_name(sequence.name())),
        SemAst::CreateIndex(index) => Element::index(qualified_name(index.name())),
        SemAst::CreateTrigger(trigger) => Element::trigger(
            qualified_name(trigger.identity().name()),
            trigger.target(catalog).map(qualified_name),
        ),
        SemAst::ObjectPrivileges(change) => {
            Element::privileges(privilege::declaration(change.declaration()))
        }
        _ => Element::unknown(),
    }
}
